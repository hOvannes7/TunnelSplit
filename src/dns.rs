//! Минимальный DNS-клиент (UDP) и разбор системных данных о DNS.
//!
//! Нужен, чтобы узнавать адреса сайтов не только «системным резолвером», а у нескольких
//! DNS-серверов сразу (провайдер, туннель, публичные): CDN вроде Cloudflare отдаёт разным
//! резолверам разные адреса одного и того же домена (см. README, «Сайты и DNS»).
//! Всё, что не требует сети, вынесено в чистые функции и покрыто тестами.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Duration;

pub const TYPE_A: u16 = 1;
pub const TYPE_AAAA: u16 = 28;

/// Собирает DNS-запрос (RD=1) на имя `name` с типом `qtype`.
pub fn build_query(id: u16, name: &str, qtype: u16) -> Result<Vec<u8>, String> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00]); // флаги: стандартный запрос, рекурсия желательна
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]); // QDCOUNT=1, остальные 0
    for label in name.trim_end_matches('.').split('.') {
        let bytes = label.as_bytes();
        if bytes.is_empty() || bytes.len() > 63 {
            return Err(format!("некорректное имя «{name}»"));
        }
        q.push(bytes.len() as u8);
        q.extend_from_slice(bytes);
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]); // класс IN
    if q.len() > 512 {
        return Err(format!("слишком длинное имя «{name}»"));
    }
    Ok(q)
}

/// Пропускает имя (с учётом сжатия) и возвращает позицию за ним.
fn skip_name(data: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *data.get(pos)? as usize;
        if len == 0 {
            return Some(pos + 1);
        }
        if len & 0xC0 == 0xC0 {
            data.get(pos + 1)?;
            return Some(pos + 2);
        }
        pos += 1 + len;
    }
}

/// Разбирает ответ: возвращает все A/AAAA из секции ответов (в том числе после цепочки
/// CNAME). NXDOMAIN и пустой ответ — это `Ok(vec![])`, прочие ошибки сервера — `Err`.
pub fn parse_response(expected_id: u16, data: &[u8]) -> Result<Vec<IpAddr>, String> {
    if data.len() < 12 {
        return Err("слишком короткий DNS-ответ".into());
    }
    let id = u16::from_be_bytes([data[0], data[1]]);
    if id != expected_id {
        return Err("чужой идентификатор в DNS-ответе".into());
    }
    let flags = u16::from_be_bytes([data[2], data[3]]);
    if flags & 0x8000 == 0 {
        return Err("это не ответ DNS".into());
    }
    match flags & 0x000F {
        0 => {}
        3 => return Ok(Vec::new()), // NXDOMAIN
        code => return Err(format!("DNS-сервер вернул код {code}")),
    }
    let qd = u16::from_be_bytes([data[4], data[5]]) as usize;
    let an = u16::from_be_bytes([data[6], data[7]]) as usize;
    let mut pos = 12;
    for _ in 0..qd {
        pos = skip_name(data, pos).ok_or("обрезанный DNS-ответ")?;
        pos += 4;
    }
    let mut out = Vec::new();
    for _ in 0..an {
        pos = skip_name(data, pos).ok_or("обрезанный DNS-ответ")?;
        let fixed = data.get(pos..pos + 10).ok_or("обрезанный DNS-ответ")?;
        let rtype = u16::from_be_bytes([fixed[0], fixed[1]]);
        let rdlen = u16::from_be_bytes([fixed[8], fixed[9]]) as usize;
        pos += 10;
        let rdata = data.get(pos..pos + rdlen).ok_or("обрезанный DNS-ответ")?;
        pos += rdlen;
        match (rtype, rdlen) {
            (TYPE_A, 4) => out.push(IpAddr::V4(Ipv4Addr::new(
                rdata[0], rdata[1], rdata[2], rdata[3],
            ))),
            (TYPE_AAAA, 16) => {
                let mut b = [0u8; 16];
                b.copy_from_slice(rdata);
                out.push(IpAddr::V6(Ipv6Addr::from(b)));
            }
            _ => {} // CNAME и прочее нам не нужно
        }
    }
    Ok(out)
}

fn next_id() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU16 = AtomicU16::new(0);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u16)
        .unwrap_or(0);
    t ^ COUNTER.fetch_add(0x9E37, Ordering::Relaxed)
}

/// Один запрос к конкретному DNS-серверу по UDP (порт 53).
pub fn query_udp(
    server: IpAddr,
    name: &str,
    qtype: u16,
    timeout: Duration,
) -> Result<Vec<IpAddr>, String> {
    let id = next_id();
    let packet = build_query(id, name, qtype)?;
    let bind: SocketAddr = if server.is_ipv4() {
        "0.0.0.0:0".parse().expect("литерал")
    } else {
        "[::]:0".parse().expect("литерал")
    };
    let socket = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    socket
        .send_to(&packet, SocketAddr::new(server, 53))
        .map_err(|e| e.to_string())?;
    let mut buf = [0u8; 1500];
    // чужие/устаревшие датаграммы пропускаем, пока не истечёт таймаут
    for _ in 0..4 {
        let (n, from) = socket
            .recv_from(&mut buf)
            .map_err(|e| format!("нет ответа от {server}: {e}"))?;
        if from.ip() != server {
            continue;
        }
        match parse_response(id, &buf[..n]) {
            Err(e) if e.starts_with("чужой") => continue,
            other => return other,
        }
    }
    Err(format!("нет ответа от {server}"))
}

// ─────────────────────── системные данные (ipconfig) ───────────────────────

fn parse_ip_token(raw: &str) -> Option<IpAddr> {
    let t = raw.trim();
    let t = t.split(['%', '(']).next().unwrap_or(t).trim();
    t.parse().ok()
}

/// Годится ли адрес как DNS-сервер, к которому можно отправить запрос.
pub fn is_usable_dns_server(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => !(a.is_unspecified() || a.is_loopback() || a.is_multicast()),
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            !(a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                || (first & 0xFFC0) == 0xFE80 // link-local: без номера интерфейса недостижим
                || (first & 0xFFC0) == 0xFEC0) // site-local «заглушки» Windows fec0:0:0:ffff::1
        }
    }
}

/// Достаёт DNS-серверы из вывода `ipconfig /all` (любая локализация Windows: строка с
/// подписью содержит «DNS», дальше идут IP, возможно по одному на строку).
pub fn parse_ipconfig_dns(text: &str) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    let mut in_dns = false;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            in_dns = false;
            continue;
        }
        let value = if let Some((label, value)) = t.split_once(" : ") {
            in_dns = label.to_uppercase().contains("DNS");
            value
        } else if t.ends_with(" :") || (t.ends_with(':') && t.contains(". .")) {
            in_dns = t.to_uppercase().contains("DNS");
            continue;
        } else {
            t // строка-продолжение: только значение
        };
        if in_dns {
            if let Some(ip) = parse_ip_token(value) {
                if is_usable_dns_server(ip) && !out.contains(&ip) {
                    out.push(ip);
                }
            }
        }
    }
    out
}

/// Разбирает вывод `ipconfig /displaydns`: имя → адреса, только для имён `domain` и его
/// поддоменов. Блоки разделены строкой из дефисов; первое значение блока — имя записи.
pub fn parse_displaydns(text: &str, domain: &str) -> BTreeMap<String, Vec<IpAddr>> {
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    let suffix = format!(".{domain}");
    let mut out: BTreeMap<String, Vec<IpAddr>> = BTreeMap::new();

    let mut flush = |name: &Option<String>, ips: &mut Vec<IpAddr>| {
        if let Some(n) = name {
            if (*n == domain || n.ends_with(&suffix)) && !ips.is_empty() {
                let entry = out.entry(n.clone()).or_default();
                for ip in ips.drain(..) {
                    if !entry.contains(&ip) {
                        entry.push(ip);
                    }
                }
            }
        }
        ips.clear();
    };

    let mut name: Option<String> = None;
    let mut ips: Vec<IpAddr> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if !t.is_empty() && t.chars().all(|c| c == '-') {
            flush(&name, &mut ips);
            name = None;
            continue;
        }
        let Some((_, value)) = t.split_once(" : ") else { continue };
        let value = value.trim();
        if name.is_none() {
            name = Some(value.trim_end_matches('.').to_ascii_lowercase());
        } else if let Some(ip) = parse_ip_token(value) {
            ips.push(ip);
        }
    }
    flush(&name, &mut ips);
    out
}

/// Годится ли найденный в DNS адрес для маршрутизации (отсекаем заглушки блокировки).
pub fn is_routable_answer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            !(a.is_unspecified() || a.is_loopback() || a.is_multicast() || a.is_broadcast()
                || a.is_link_local())
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            !(a.is_unspecified()
                || a.is_loopback()
                || a.is_multicast()
                || (first & 0xFFC0) == 0xFE80)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// Строит ответ с заданными ответами (A/AAAA/CNAME) и использованием сжатия имён.
    fn make_response(id: u16, rcode: u16, answers: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&id.to_be_bytes());
        r.extend_from_slice(&(0x8180u16 | rcode).to_be_bytes());
        r.extend_from_slice(&[0, 1]);
        r.extend_from_slice(&(answers.len() as u16).to_be_bytes());
        r.extend_from_slice(&[0, 0, 0, 0]);
        // вопрос: x.com A IN
        r.extend_from_slice(&[1, b'x', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1]);
        for (t, rdata) in answers {
            r.extend_from_slice(&[0xC0, 12]); // сжатое имя -> смещение 12
            r.extend_from_slice(&t.to_be_bytes());
            r.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
            r.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            r.extend_from_slice(rdata);
        }
        r
    }

    #[test]
    fn builds_valid_query() {
        let q = build_query(0x1234, "x.com", TYPE_A).unwrap();
        assert_eq!(&q[..2], &[0x12, 0x34]);
        assert_eq!(&q[12..], &[1, b'x', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1]);
        assert!(build_query(1, "a..b", TYPE_A).is_err());
        assert!(build_query(1, &"a".repeat(64), TYPE_A).is_err());
    }

    #[test]
    fn parses_a_and_aaaa_and_skips_cname() {
        let resp = make_response(
            7,
            0,
            &[
                (5, vec![1, b'c', 0]), // CNAME — игнорируем
                (TYPE_A, vec![172, 66, 0, 227]),
                (TYPE_A, vec![162, 159, 140, 229]),
                (TYPE_AAAA, ip("2606:4700::6810:84e5").to_string().parse::<Ipv6Addr>().unwrap().octets().to_vec()),
            ],
        );
        let got = parse_response(7, &resp).unwrap();
        assert_eq!(
            got,
            vec![ip("172.66.0.227"), ip("162.159.140.229"), ip("2606:4700::6810:84e5")]
        );
    }

    #[test]
    fn nxdomain_is_empty_but_other_errors_fail() {
        assert_eq!(parse_response(9, &make_response(9, 3, &[])).unwrap(), Vec::<IpAddr>::new());
        assert!(parse_response(9, &make_response(9, 2, &[])).is_err());
        assert!(parse_response(9, &make_response(8, 0, &[])).is_err());
        assert!(parse_response(1, &[0u8; 5]).is_err());
    }

    #[test]
    fn truncated_answer_is_an_error_not_a_panic() {
        let mut resp = make_response(3, 0, &[(TYPE_A, vec![1, 2, 3, 4])]);
        resp.truncate(resp.len() - 2);
        assert!(parse_response(3, &resp).is_err());
    }

    const IPCONFIG_EN: &str = "
Ethernet adapter Ethernet:

   Connection-specific DNS Suffix  . :
   Description . . . . . . . . . . . : Realtek PCIe GbE
   IPv4 Address. . . . . . . . . . . : 192.168.100.5(Preferred)
   Default Gateway . . . . . . . . . : 192.168.100.1
   DNS Servers . . . . . . . . . . . : 192.168.100.1
                                       8.8.4.4
                                       fe80::1%8
   NetBIOS over Tcpip. . . . . . . . : Enabled

Ethernet adapter TunnelSplit:

   DNS Servers . . . . . . . . . . . : 1.1.1.1
                                       fec0:0:0:ffff::1%1
";

    const IPCONFIG_RU: &str = "
Адаптер Ethernet Ethernet:

   DNS-суффикс подключения . . . . . : lan
   Основной шлюз. . . . . . . . . : 192.168.100.1
   DNS-серверы. . . . . . . . . . . : 192.168.100.1
                                       2a00:1234::53
   NetBIOS через TCP/IP. . . . . . . : Включен
";

    #[test]
    fn ipconfig_dns_english_skips_stubs_and_dedupes() {
        let got = parse_ipconfig_dns(IPCONFIG_EN);
        assert_eq!(got, vec![ip("192.168.100.1"), ip("8.8.4.4"), ip("1.1.1.1")]);
    }

    #[test]
    fn ipconfig_dns_russian_locale() {
        let got = parse_ipconfig_dns(IPCONFIG_RU);
        assert_eq!(got, vec![ip("192.168.100.1"), ip("2a00:1234::53")]);
    }

    const DISPLAYDNS: &str = "
Windows IP Configuration

    api.x.com
    ----------------------------------------
    Record Name . . . . . : api.x.com
    Record Type . . . . . : 1
    Time To Live  . . . . : 120
    Data Length . . . . . : 4
    Section . . . . . . . : Answer
    A (Host) Record . . . : 162.159.140.229

    ----------------------------------------
    Record Name . . . . . : x.com
    Record Type . . . . . : 1
    A (Host) Record . . . : 172.66.0.227

    ----------------------------------------
    Record Name . . . . . : notx.com
    A (Host) Record . . . : 9.9.9.9

    ----------------------------------------
    Record Name . . . . . : media.x.com
    Record Type . . . . . : 28
    AAAA Record . . . . . : 2606:4700::1

    ----------------------------------------
    Record Name . . . . . : www.x.com
    Record Type . . . . . : 5
    CNAME Record  . . . . : x.com
";

    #[test]
    fn displaydns_collects_domain_and_subdomains_only() {
        let got = parse_displaydns(DISPLAYDNS, "x.com");
        assert_eq!(got.len(), 3);
        assert_eq!(got["api.x.com"], vec![ip("162.159.140.229")]);
        assert_eq!(got["x.com"], vec![ip("172.66.0.227")]);
        assert_eq!(got["media.x.com"], vec![ip("2606:4700::1")]);
        assert!(!got.contains_key("notx.com"));
        assert!(!got.contains_key("www.x.com")); // CNAME без адресов
    }

    #[test]
    fn answer_filter_drops_sinkholes() {
        assert!(!is_routable_answer(ip("0.0.0.0")));
        assert!(!is_routable_answer(ip("127.0.0.1")));
        assert!(!is_routable_answer(ip("::")));
        assert!(!is_routable_answer(ip("::1")));
        assert!(is_routable_answer(ip("172.66.0.227")));
        assert!(is_routable_answer(ip("2606:4700::1")));
    }
}
