//! Работа с таблицей маршрутов и службами Windows (через `netsh` / `sc`).
//!
//! Всё, что запускает дочерние процессы, делает это без окна консоли.
//! На не-Windows модуль собирается (для тестов и режима `linux-preview`), но команды
//! просто не находят `netsh`/`sc` и возвращают ошибки.

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use ipnet::{IpNet, Ipv6Net};

const ROUTE_METRIC: &str = "5";
/// Сколько `netsh` запускать одновременно при массовом добавлении/удалении маршрутов.
const PARALLEL_JOBS: usize = 8;

/// Запускает консольную утилиту без мелькающего окна консоли
/// (важно для GUI-приложения, у которого своей консоли нет).
pub(crate) fn quiet(program: &str) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Запущен ли процесс с повышенными правами (UAC).
#[cfg(windows)]
pub fn is_admin() -> bool {
    quiet("whoami")
        .arg("/groups")
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            s.contains("S-1-16-12288") || s.contains("S-1-16-16384")
        })
        .unwrap_or(false)
}

/// Вне Windows туннель не поднимается; «админом» считаемся, чтобы окно было доступно
/// для разработки (см. feature `linux-preview`).
#[cfg(not(windows))]
pub fn is_admin() -> bool {
    true
}

fn netsh_message(out: &std::process::Output) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.trim().to_string()
}

// На Windows add_route/delete_route идут через API (см. ниже), а `family` остаётся для тестов.
#[allow(dead_code)]
fn family(net: &IpNet) -> &'static str {
    match net {
        IpNet::V4(_) => "ipv4",
        IpNet::V6(_) => "ipv6",
    }
}

/// Добавляет маршрут `net` через интерфейс `iface` (метрика 5, active store).
/// IPv4: next hop 0.0.0.0. IPv6: без next hop — маршрут «на канале» через адаптер.
#[cfg(windows)]
fn forward_row(
    iface: &str,
    net: &IpNet,
) -> Result<windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPFORWARD_ROW2> {
    use windows_sys::Win32::NetworkManagement::IpHelper::*;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let alias: Vec<u16> = iface.encode_utf16().chain(Some(0)).collect();
    // SAFETY: структуры инициализируются системной функцией, строка оканчивается нулём.
    unsafe {
        let mut row: MIB_IPFORWARD_ROW2 = std::mem::zeroed();
        InitializeIpForwardEntry(&mut row);
        let code = ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut row.InterfaceLuid);
        if code != 0 {
            bail!("адаптер «{iface}» не найден (код {code})");
        }
        match net {
            IpNet::V4(n) => {
                row.DestinationPrefix.Prefix.Ipv4.sin_family = AF_INET;
                row.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr =
                    u32::from_ne_bytes(n.network().octets());
                row.NextHop.Ipv4.sin_family = AF_INET;
            }
            IpNet::V6(n) => {
                row.DestinationPrefix.Prefix.Ipv6.sin6_family = AF_INET6;
                row.DestinationPrefix.Prefix.Ipv6.sin6_addr.u.Byte = n.network().octets();
                row.NextHop.Ipv6.sin6_family = AF_INET6;
            }
        }
        row.DestinationPrefix.PrefixLength = net.prefix_len();
        row.Metric = ROUTE_METRIC.parse().unwrap_or(5);
        Ok(row)
    }
}

/// Добавляет маршрут напрямую через API Windows: без запуска `netsh` на каждый адрес.
#[cfg(windows)]
pub fn add_route(iface: &str, net: &IpNet) -> Result<()> {
    use windows_sys::Win32::NetworkManagement::IpHelper::CreateIpForwardEntry2;
    let row = forward_row(iface, net)?;
    // SAFETY: row полностью заполнена.
    let code = unsafe { CreateIpForwardEntry2(&row) };
    // 5010 — такой маршрут уже есть.
    if code != 0 && code != 5010 {
        bail!("не удалось добавить маршрут {net} через «{iface}»: код {code}");
    }
    Ok(())
}

#[cfg(windows)]
pub fn delete_route(iface: &str, net: &IpNet) -> Result<()> {
    use windows_sys::Win32::NetworkManagement::IpHelper::DeleteIpForwardEntry2;
    let row = forward_row(iface, net)?;
    // SAFETY: row полностью заполнена.
    let code = unsafe { DeleteIpForwardEntry2(&row) };
    if code != 0 {
        bail!("не удалось удалить маршрут {net} через «{iface}»: код {code}");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn add_route(iface: &str, net: &IpNet) -> Result<()> {
    let mut args: Vec<String> = vec![
        "interface".into(),
        family(net).into(),
        "add".into(),
        "route".into(),
        format!("prefix={net}"),
        format!("interface={iface}"),
    ];
    if matches!(net, IpNet::V4(_)) {
        args.push("nexthop=0.0.0.0".into());
    }
    args.push(format!("metric={ROUTE_METRIC}"));
    args.push("store=active".into());
    let out = quiet("netsh").args(&args).output()?;
    if !out.status.success() {
        bail!(
            "не удалось добавить маршрут {net} через «{iface}»: {}",
            netsh_message(&out)
        );
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn delete_route(iface: &str, net: &IpNet) -> Result<()> {
    let out = quiet("netsh")
        .args([
            "interface",
            family(net),
            "delete",
            "route",
            &format!("prefix={net}"),
            &format!("interface={iface}"),
            "store=active",
        ])
        .output()?;
    if !out.status.success() {
        bail!(
            "не удалось удалить маршрут {net} через «{iface}»: {}",
            netsh_message(&out)
        );
    }
    Ok(())
}

/// Назначает IPv6-адрес адаптеру: `netsh interface ipv6 add address … address=<адрес>/<префикс>`.
///
/// Штатный `set_network_addresses_tuple` из wintun-bindings для IPv6 передаёт `mask=`,
/// а netsh для IPv6 принимает только префикс в самом адресе, поэтому адрес ставим сами.
pub fn set_ipv6_address(iface: &str, addr: &Ipv6Net) -> Result<()> {
    let out = quiet("netsh")
        .args([
            "interface",
            "ipv6",
            "add",
            "address",
            &format!("interface={iface}"),
            &format!("address={}/{}", addr.addr(), addr.prefix_len()),
            "store=active",
        ])
        .output()?;
    if !out.status.success() {
        let msg = netsh_message(&out);
        // «Объект уже существует» — адрес уже назначен, это нормально
        if msg.contains("exists") || msg.contains("существует") {
            return Ok(());
        }
        bail!("не удалось назначить IPv6-адрес {addr} адаптеру «{iface}»: {msg}");
    }
    Ok(())
}

/// Выполняет `job` для каждой сети в несколько потоков. Порядок результатов не определён.
fn run_parallel<F>(nets: &[IpNet], job: F) -> Vec<(IpNet, std::result::Result<(), String>)>
where
    F: Fn(&IpNet) -> Result<()> + Sync,
{
    if nets.is_empty() {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(nets.len()));
    let workers = nets.len().min(PARALLEL_JOBS);
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(net) = nets.get(i) else { break };
                let r = job(net).map_err(|e| format!("{e:#}"));
                results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((*net, r));
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Итог массовой операции с маршрутами.
#[derive(Debug, Default)]
pub struct BatchResult {
    pub ok: Vec<IpNet>,
    pub failed: Vec<(IpNet, String)>,
}

fn collect(results: Vec<(IpNet, std::result::Result<(), String>)>) -> BatchResult {
    let mut out = BatchResult::default();
    for (net, r) in results {
        match r {
            Ok(()) => out.ok.push(net),
            Err(e) => out.failed.push((net, e)),
        }
    }
    out
}

/// Добавляет много маршрутов параллельно. Редкие сбои (например, Windows ещё не
/// «увидела» адаптер) добираются повторной последовательной попыткой.
pub fn add_many(iface: &str, nets: &[IpNet]) -> BatchResult {
    let mut res = collect(run_parallel(nets, |n| add_route(iface, n)));
    if !res.failed.is_empty() && res.failed.len() <= 8 {
        let retry: Vec<IpNet> = res.failed.drain(..).map(|(n, _)| n).collect();
        thread::sleep(Duration::from_millis(300));
        for net in retry {
            match add_route(iface, &net) {
                Ok(()) => res.ok.push(net),
                Err(e) => res.failed.push((net, format!("{e:#}"))),
            }
        }
    }
    res
}

/// Удаляет много маршрутов параллельно (ошибки не важны — маршрута уже может не быть).
pub fn delete_many(iface: &str, nets: &[IpNet]) -> BatchResult {
    collect(run_parallel(nets, |n| delete_route(iface, n)))
}

/// Что изменилось при синхронизации маршрутов.
#[derive(Debug, Default)]
pub struct SyncReport {
    pub added: usize,
    pub removed: usize,
    pub failed: Vec<String>,
}

/// Приводит набор маршрутов через интерфейс к `desired`.
/// `current` обновляется в соответствии с тем, что реально получилось.
pub fn sync_routes(iface: &str, current: &mut Vec<IpNet>, desired: &[IpNet]) -> SyncReport {
    let cur: BTreeSet<IpNet> = current.iter().copied().collect();
    let des: BTreeSet<IpNet> = desired.iter().copied().collect();

    let to_remove: Vec<IpNet> = cur.difference(&des).copied().collect();
    let to_add: Vec<IpNet> = des.difference(&cur).copied().collect();

    let mut report = SyncReport::default();

    let removed = delete_many(iface, &to_remove);
    // Что не удалилось — осталось в таблице, считаем маршрут по-прежнему действующим.
    let still_there: BTreeSet<IpNet> = removed.failed.iter().map(|(n, _)| *n).collect();
    current.retain(|n| !to_remove.contains(n) || still_there.contains(n));
    report.removed = removed.ok.len();

    let added = add_many(iface, &to_add);
    report.added = added.ok.len();
    current.extend(added.ok.iter().copied());
    for (net, err) in added.failed {
        report.failed.push(format!("{net}: {err}"));
    }
    report
}

fn service_running(name: &str) -> bool {
    quiet("sc")
        .args(["query", name])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("RUNNING"))
        .unwrap_or(false)
}

/// Имена служб официального WireGuard (`WireGuardTunnel$*`) в системе.
fn wireguard_service_names() -> Result<Vec<String>> {
    let out = quiet("sc").args(["query", "state=", "all"]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(pos) = line.find("WireGuardTunnel$") {
            let name = line[pos..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(':')
                .to_string();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// Останавливает запущенные службы официального WireGuard, чтобы не было конфликта
/// адресов/маршрутов. Возвращает список остановленных служб.
pub fn stop_official_wireguard() -> Result<Vec<String>> {
    let mut stopped = Vec::new();
    for name in wireguard_service_names()? {
        if !service_running(&name) {
            continue;
        }
        let _ = quiet("sc").args(["stop", &name]).output();
        for _ in 0..20 {
            if !service_running(&name) {
                break;
            }
            thread::sleep(Duration::from_millis(500));
        }
        stopped.push(name);
    }
    if !stopped.is_empty() {
        // дать Windows убрать адаптер остановленной службы
        thread::sleep(Duration::from_millis(500));
    }
    Ok(stopped)
}

/// Запускает службы обратно (не ждёт их полного старта).
pub fn start_services(names: &[String]) {
    for name in names {
        let _ = quiet("sc").args(["start", name]).output();
    }
}

/// Есть ли интерфейс с таким именем (по выводу `netsh interface show interface`).
pub fn adapter_exists(name: &str) -> bool {
    quiet("netsh")
        .args(["interface", "show", "interface"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.split_whitespace().last() == Some(name))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn parallel_runner_visits_each_net_once() {
        let nets: Vec<IpNet> = (0..100u8)
            .map(|i| format!("10.0.{i}.0/24").parse().unwrap())
            .collect();
        let calls = AtomicUsize::new(0);
        let res = run_parallel(&nets, |n| {
            calls.fetch_add(1, Ordering::SeqCst);
            if let IpNet::V4(v4) = n {
                if v4.addr().octets()[2] % 10 == 0 {
                    bail!("нет")
                }
            }
            Ok(())
        });
        assert_eq!(calls.load(Ordering::SeqCst), 100);
        assert_eq!(res.len(), 100);
        let batch = collect(res);
        assert_eq!(batch.failed.len(), 10);
        assert_eq!(batch.ok.len(), 90);
    }

    #[test]
    fn parallel_runner_handles_both_families() {
        let nets: Vec<IpNet> = vec![
            "10.0.0.0/8".parse().unwrap(),
            "2001:db8::/32".parse().unwrap(),
            "::/1".parse().unwrap(),
        ];
        let batch = collect(run_parallel(&nets, |_| Ok(())));
        assert_eq!(batch.ok.len(), 3);
        assert!(batch.failed.is_empty());
    }

    #[test]
    fn family_matches_net_kind() {
        assert_eq!(family(&"10.0.0.0/8".parse().unwrap()), "ipv4");
        assert_eq!(family(&"::/1".parse().unwrap()), "ipv6");
    }

    #[test]
    fn parallel_runner_handles_empty_input() {
        assert!(run_parallel(&[], |_| Ok(())).is_empty());
    }
}
