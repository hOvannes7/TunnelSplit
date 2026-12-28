use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use ipnet::{Ipv4Net, Ipv6Net};

/// Разобранный WireGuard-профиль. Ключи намеренно не реализуют Debug,
/// чтобы случайно не утечь ими в логи.
#[derive(Clone)]
pub struct Profile {
    pub interface: Interface,
    pub peer: Peer,
}

#[derive(Clone)]
pub struct Interface {
    pub private_key: [u8; 32],
    pub addresses: Vec<Ipv4Net>,
    /// IPv6-адреса интерфейса (может не быть — как в большинстве клиентских конфигов).
    pub addresses_v6: Vec<Ipv6Net>,
    pub dns: Vec<IpAddr>,
    pub listen_port: Option<u16>,
    pub mtu: Option<u16>,
}

#[derive(Clone)]
pub struct Peer {
    pub public_key: [u8; 32],
    pub preshared_key: Option<[u8; 32]>,
    pub endpoint: SocketAddr,
    pub allowed_ips: Vec<Ipv4Net>,
    /// IPv6-часть AllowedIPs (например, `::/0`).
    pub allowed_ips_v6: Vec<Ipv6Net>,
    /// Есть ли в AllowedIPs хоть один IPv6-префикс (удобный флаг для интерфейса).
    pub allowed_ips_has_v6: bool,
    pub persistent_keepalive: Option<u16>,
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("не могу прочитать профиль {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("некорректный профиль {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut section = String::new();
        let mut iface_kv: Vec<(String, String)> = Vec::new();
        let mut peers_kv: Vec<Vec<(String, String)>> = Vec::new();

        for (idx, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = line[1..line.len() - 1].trim().to_ascii_lowercase();
                match name.as_str() {
                    "interface" => {}
                    "peer" => peers_kv.push(Vec::new()),
                    other => bail!("строка {}: неизвестная секция [{other}]", idx + 1),
                }
                section = name;
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                bail!("строка {}: ожидается «Ключ = Значение»", idx + 1);
            };
            let key = k.trim().to_ascii_lowercase();
            let value = v.trim().to_string();
            match section.as_str() {
                "interface" => iface_kv.push((key, value)),
                "peer" => peers_kv
                    .last_mut()
                    .context("строка: параметр вне секции [Peer]")?
                    .push((key, value)),
                _ => bail!("строка {}: параметр вне секции [Interface]/[Peer]", idx + 1),
            }
        }

        let iface_get = |key: &str| -> Option<&str> {
            iface_kv
                .iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };

        let private_key = parse_key(
            iface_get("privatekey").context("в [Interface] нет PrivateKey")?,
        )
        .context("PrivateKey")?;

        let addresses_raw = iface_get("address").context("в [Interface] нет Address")?;
        let mut addresses = Vec::new();
        let mut addresses_v6 = Vec::new();
        for part in addresses_raw.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Ok(net) = part.parse::<Ipv4Net>() {
                addresses.push(net);
            } else if let Ok(net) = part.parse::<Ipv6Net>() {
                addresses_v6.push(net);
            } else {
                bail!("некорректный Address «{part}»");
            }
        }
        if addresses.is_empty() && addresses_v6.is_empty() {
            bail!("в [Interface] нет ни одного адреса в Address");
        }
        let mut dns = Vec::new();
        if let Some(raw) = iface_get("dns") {
            for part in raw.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                let ip: IpAddr = part
                    .parse()
                    .map_err(|_| anyhow!("DNS «{part}» — нужен IP-адрес"))?;
                dns.push(ip);
            }
        }

        let listen_port = match iface_get("listenport") {
            Some(v) => Some(v.parse::<u16>().context("некорректный ListenPort")?),
            None => None,
        };
        let mtu = match iface_get("mtu") {
            Some(v) => Some(v.parse::<u16>().context("некорректный MTU")?),
            None => None,
        };

        if peers_kv.is_empty() {
            bail!("в профиле нет секции [Peer]");
        }
        if peers_kv.len() > 1 {
            bail!(
                "в профиле {} пира(ов), а TunnelSplit пока умеет только одного",
                peers_kv.len()
            );
        }

        let peer_kv = &peers_kv[0];
        let peer_get = |key: &str| -> Option<&str> {
            peer_kv
                .iter()
                .rev()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };

        let public_key = parse_key(
            peer_get("publickey").context("в [Peer] нет PublicKey")?,
        )
        .context("PublicKey")?;

        let preshared_key = match peer_get("presharedkey") {
            Some(v) if !v.is_empty() => Some(parse_key(v).context("PresharedKey")?),
            _ => None,
        };

        let endpoint = parse_endpoint(peer_get("endpoint").context("в [Peer] нет Endpoint")?)?;

        let mut allowed_ips = Vec::new();
        let mut allowed_ips_v6 = Vec::new();
        if let Some(raw) = peer_get("allowedips") {
            for part in raw.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                if let Ok(net) = part.parse::<Ipv4Net>() {
                    allowed_ips.push(net.trunc());
                } else if let Ok(net) = part.parse::<Ipv6Net>() {
                    allowed_ips_v6.push(net.trunc());
                } else {
                    bail!("некорректный AllowedIPs «{part}»");
                }
            }
        }
        let allowed_ips_has_v6 = !allowed_ips_v6.is_empty();
        let persistent_keepalive = match peer_get("persistentkeepalive") {
            Some(v) => {
                let k: u16 = v.parse().context("некорректный PersistentKeepalive")?;
                if k == 0 {
                    None
                } else {
                    Some(k)
                }
            }
            None => None,
        };

        Ok(Profile {
            interface: Interface {
                private_key,
                addresses,
                addresses_v6,
                dns,
                listen_port,
                mtu,
            },
            peer: Peer {
                public_key,
                preshared_key,
                endpoint,
                allowed_ips,
                allowed_ips_v6,
                allowed_ips_has_v6,
                persistent_keepalive,
            },
        })
    }
}

fn parse_key(s: &str) -> Result<[u8; 32]> {
    let bytes = STANDARD
        .decode(s.trim())
        .map_err(|_| anyhow!("ключ не декодируется из base64"))?;
    let len = bytes.len();
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow!("ключ должен быть длиной 32 байта, а не {len}"))?;
    Ok(arr)
}

fn parse_endpoint(s: &str) -> Result<SocketAddr> {
    if let Ok(addr) = s.parse::<SocketAddr>() {
        return Ok(addr);
    }
    let addrs: Vec<SocketAddr> = s
        .to_socket_addrs()
        .map_err(|e| anyhow!("не могу разрешить endpoint «{s}»: {e}"))?
        .collect();
    addrs
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("endpoint «{s}» не дал адресов"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        let key = STANDARD.encode([7u8; 32]);
        format!(
            "[Interface]\nPrivateKey = {key}\nAddress = 10.77.0.2/24\nDNS = 1.1.1.1, 8.8.8.8\n\n[Peer]\nPublicKey = {key}\nPresharedKey = {key}\nAllowedIPs = 0.0.0.0/0, ::/0\nPersistentKeepalive = 25\nEndpoint = 203.0.113.10:51820\n"
        )
    }

    #[test]
    fn parses_valid_conf() {
        let p = Profile::parse(&sample()).unwrap();
        assert_eq!(p.interface.addresses.len(), 1);
        assert_eq!(p.interface.addresses[0].to_string(), "10.77.0.2/24");
        assert_eq!(p.interface.dns.len(), 2);
        assert_eq!(p.peer.endpoint.to_string(), "203.0.113.10:51820");
        assert_eq!(p.peer.allowed_ips.len(), 1);
        assert!(p.peer.allowed_ips_has_v6);
        assert_eq!(p.peer.allowed_ips_v6.len(), 1);
        assert_eq!(p.peer.allowed_ips_v6[0].to_string(), "::/0");
        assert!(p.interface.addresses_v6.is_empty());
        assert_eq!(p.peer.persistent_keepalive, Some(25));
    }

    #[test]
    fn keeps_ipv6_address_and_allowed_ips() {
        let text = sample()
            .replace("Address = 10.77.0.2/24", "Address = 10.77.0.2/24, fd00::2/64")
            .replace("AllowedIPs = 0.0.0.0/0, ::/0", "AllowedIPs = 10.77.0.0/24, 2000::/3, fd00::/64");
        let p = Profile::parse(&text).unwrap();
        assert_eq!(p.interface.addresses.len(), 1);
        assert_eq!(p.interface.addresses_v6.len(), 1);
        assert_eq!(p.interface.addresses_v6[0].to_string(), "fd00::2/64");
        assert_eq!(p.peer.allowed_ips.len(), 1);
        assert_eq!(p.peer.allowed_ips_v6.len(), 2);
    }

    #[test]
    fn accepts_ipv6_only_address_and_ipv6_endpoint() {
        let text = sample()
            .replace("Address = 10.77.0.2/24", "Address = fd00::2/128")
            .replace("Endpoint = 203.0.113.10:51820", "Endpoint = [2001:db8::5]:51820");
        let p = Profile::parse(&text).unwrap();
        assert!(p.interface.addresses.is_empty());
        assert_eq!(p.interface.addresses_v6.len(), 1);
        assert_eq!(p.peer.endpoint.to_string(), "[2001:db8::5]:51820");
    }

    #[test]
    fn rejects_profile_without_any_address() {
        let text = sample().replace("Address = 10.77.0.2/24\n", "");
        assert!(Profile::parse(&text).is_err());
    }

    #[test]
    fn rejects_bad_key() {
        let text = sample().replace("PrivateKey = ", "PrivateKey = !!!");
        assert!(Profile::parse(&text).is_err());
    }

    #[test]
    fn rejects_two_peers() {
        let text = format!("{}\n[Peer]\nPublicKey = {}\nEndpoint = 1.2.3.4:5\n", sample(), STANDARD.encode([1u8; 32]));
        assert!(Profile::parse(&text).is_err());
    }
}
