//! Автозапуск при входе в Windows через планировщик заданий.
//!
//! Выбран планировщик (триггер «при входе» + «наивысшие права»), а не `HKCU\...\Run`:
//! TunnelSplit нужны права администратора, и через `Run` на каждом входе всплывал бы UAC.
//! Задание создаётся из XML, чтобы отключить условия «только от сети» — иначе на ноутбуке
//! от батареи оно бы не запускалось.

use std::path::Path;

use anyhow::Result;

pub const TASK_NAME: &str = "TunnelSplit";
/// Аргумент, с которым запускается автозапуск: окно не показываем, живём в трее.
pub const TRAY_ARG: &str = "--tray";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// XML задания планировщика. `user` — `ДОМЕН\имя` текущего пользователя.
pub fn task_xml(exe: &Path, user: &str) -> String {
    let exe = xml_escape(&exe.to_string_lossy());
    let user = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Запуск TunnelSplit при входе в Windows</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>PT5S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <StartWhenAvailable>true</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{TRAY_ARG}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// Кодирует XML в UTF-16 LE с BOM — формат, который гарантированно принимает schtasks.
pub fn to_utf16_le_bom(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[cfg(windows)]
mod imp {
    use super::*;
    use anyhow::bail;

    fn schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
        crate::routes::quiet("schtasks").args(args).output()
    }

    pub fn is_enabled() -> bool {
        schtasks(&["/Query", "/TN", TASK_NAME])
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// Существует ли задание и указывает ли оно на этот exe (после переноса программы — нет).
    pub fn is_current(exe: &Path) -> bool {
        schtasks(&["/Query", "/TN", TASK_NAME, "/XML"])
            .map(|o| {
                o.status.success()
                    && String::from_utf8_lossy(&o.stdout)
                        .contains(&xml_escape(&exe.to_string_lossy()))
            })
            .unwrap_or(false)
    }

    pub fn set_enabled(exe: &Path, enabled: bool) -> Result<()> {
        if !enabled {
            if !is_enabled() {
                return Ok(());
            }
            let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
            if !out.status.success() {
                bail!(
                    "не удалось убрать автозапуск: {}",
                    String::from_utf8_lossy(&out.stdout).trim()
                );
            }
            return Ok(());
        }
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(d), Ok(u)) if !d.is_empty() => format!("{d}\\{u}"),
            (_, Ok(u)) => u,
            _ => bail!("не удалось определить имя пользователя Windows"),
        };
        let xml_path = std::env::temp_dir().join("tunnelsplit-task.xml");
        std::fs::write(&xml_path, to_utf16_le_bom(&task_xml(exe, &user)))?;
        let out = schtasks(&[
            "/Create",
            "/TN",
            TASK_NAME,
            "/XML",
            &xml_path.to_string_lossy(),
            "/F",
        ]);
        let _ = std::fs::remove_file(&xml_path);
        let out = out?;
        if !out.status.success() {
            bail!(
                "не удалось создать автозапуск: {}{}",
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn is_enabled() -> bool {
        false
    }

    pub fn is_current(_exe: &Path) -> bool {
        false
    }

    pub fn set_enabled(_exe: &Path, _enabled: bool) -> Result<()> {
        Ok(())
    }
}

/// Есть ли задание автозапуска в системе.
pub fn is_enabled() -> bool {
    imp::is_enabled()
}

/// Есть ли задание, указывающее именно на этот exe.
pub fn is_current(exe: &Path) -> bool {
    imp::is_current(exe)
}

/// Создаёт (пересоздаёт, чтобы обновить путь к exe) или удаляет задание автозапуска.
pub fn set_enabled(exe: &Path, enabled: bool) -> Result<()> {
    imp::set_enabled(exe, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_has_highest_privileges_logon_trigger_and_no_battery_limits() {
        let xml = task_xml(Path::new(r"C:\Program Files\Tunnel & Split\TunnelSplit.exe"), r"PC\Герман");
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains(r"<UserId>PC\Герман</UserId>"));
        assert!(xml.contains("Tunnel &amp; Split"));
        assert!(xml.contains("<Arguments>--tray</Arguments>"));
    }

    #[test]
    fn utf16_has_bom_and_roundtrips() {
        let b = to_utf16_le_bom("aЯ");
        assert_eq!(&b[..2], &[0xFF, 0xFE]);
        let units: Vec<u16> = b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "aЯ");
    }
}
