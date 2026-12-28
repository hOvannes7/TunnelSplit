//! История загруженных WireGuard-конфигов.
//!
//! Каждый выбранный пользователем `.conf` сохраняется копией в папку `profiles/`
//! рядом с `profile.conf`, а список профилей хранится в `profiles.toml`.
//! Так пользователь может переключать конфиги из выпадающего списка, не разыскивая
//! исходные файлы по компьютеру.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Один сохранённый профиль из истории.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProfile {
    /// Отображаемое имя конфига (имя файла без `.conf`), например «German-My-PC».
    pub name: String,
    /// Имя файла-копии внутри папки `profiles/`.
    pub file: String,
}

/// Список сохранённых профилей (`profiles.toml`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilesFile {
    #[serde(default)]
    pub profiles: Vec<SavedProfile>,
    /// Имя выбранного профиля (совпадает с `SavedProfile::name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
}

/// Отображаемое имя конфига: имя файла без расширения `.conf`.
pub fn display_name(path: &Path) -> String {
    let raw = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let trimmed = raw.trim();
    let stem = if trimmed.to_ascii_lowercase().ends_with(".conf") {
        trimmed[..trimmed.len() - 5].trim()
    } else {
        trimmed
    };
    if stem.is_empty() {
        "profile".to_string()
    } else {
        stem.to_string()
    }
}

/// Безопасное имя файла-копии для профиля (убирает символы, запрещённые в Windows).
pub fn file_name_for(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = sanitized.trim().trim_end_matches(['.', ' ']).to_string();
    let mut out = if cleaned.is_empty() {
        "profile".to_string()
    } else {
        cleaned
    };
    // Зарезервированные имена устройств Windows.
    let upper = out.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        out = format!("_{out}");
    }
    format!("{out}.conf")
}

impl ProfilesFile {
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

    /// Позиция профиля с таким именем (без учёта регистра).
    pub fn position(&self, name: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Позиция профиля по имени сохранённого файла (без учёта регистра).
    pub fn position_by_file(&self, file: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|p| p.file.eq_ignore_ascii_case(file))
    }

    /// Индекс выбранного профиля, если он есть в списке.
    pub fn active_index(&self) -> Option<usize> {
        let active = self.active.as_deref()?;
        self.position(active)
    }

    /// Имена профилей для выпадающего списка.
    pub fn names(&self) -> Vec<String> {
        self.profiles.iter().map(|p| p.name.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_strips_conf_extension() {
        assert_eq!(display_name(Path::new(r"C:\a\German-My-PC.conf")), "German-My-PC");
        assert_eq!(display_name(Path::new("work-vpn.CONF")), "work-vpn");
        assert_eq!(display_name(Path::new("my.vpn.conf")), "my.vpn");
        assert_eq!(display_name(Path::new("plain")), "plain");
        assert_eq!(display_name(Path::new(".conf")), "profile");
    }

    #[test]
    fn file_name_for_sanitizes_windows_names() {
        assert_eq!(file_name_for("German-My-PC"), "German-My-PC.conf");
        assert_eq!(file_name_for("мой vpn"), "мой vpn.conf");
        assert_eq!(file_name_for("a:b/c*d"), "a_b_c_d.conf");
        assert_eq!(file_name_for("CON"), "_CON.conf");
        assert_eq!(file_name_for("com1"), "_com1.conf");
        assert_eq!(file_name_for("   "), "profile.conf");
        assert_eq!(file_name_for("trailing."), "trailing.conf");
    }

    #[test]
    fn profiles_roundtrip_and_lookup() {
        let list = ProfilesFile {
            profiles: vec![
                SavedProfile {
                    name: "work-vpn".into(),
                    file: "work-vpn.conf".into(),
                },
                SavedProfile {
                    name: "home-lan".into(),
                    file: "home-lan.conf".into(),
                },
            ],
            active: Some("home-lan".into()),
        };
        let text = toml::to_string_pretty(&list).unwrap();
        let back: ProfilesFile = toml::from_str(&text).unwrap();
        assert_eq!(back, list);
        assert_eq!(back.position("WORK-VPN"), Some(0));
        assert_eq!(back.position_by_file("Home-Lan.conf"), Some(1));
        assert_eq!(back.active_index(), Some(1));
        assert_eq!(back.names(), vec!["work-vpn".to_string(), "home-lan".to_string()]);
    }

    #[test]
    fn old_or_empty_file_loads_as_default() {
        let empty: ProfilesFile = toml::from_str("").unwrap();
        assert!(empty.profiles.is_empty());
        assert_eq!(empty.active, None);
        assert_eq!(empty.active_index(), None);
    }
}
