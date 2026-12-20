//! Находит `wintun.dll` и встраивает её в exe.
//!
//! Порядок поиска: `vendor/<arch>/wintun.dll` → `vendor/wintun.dll` →
//! исходники крейта `wintun-bindings` в кэше cargo. Положенная в `vendor/` копия —
//! основной путь: он не зависит от того, успел ли cargo распаковать зависимости.
//!
//! Результат:
//! * `cfg(embedded_wintun)` + переменная `TUNNELSPLIT_WINTUN_EMBED` — DLL вшита в exe
//!   (при запуске, если рядом с exe её нет, она распаковывается в `%LOCALAPPDATA%`);
//! * копия DLL кладётся рядом с exe в `target/<profile>/` для удобства.

use std::env;
use std::fs;
use std::path::PathBuf;

#[path = "src/icon.rs"]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=src/icon.rs");
    println!("cargo:rerun-if-env-changed=TUNNELSPLIT_WINTUN_DLL");
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rustc-check-cfg=cfg(embedded_wintun)");

    if env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() != "windows" {
        return;
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default().as_str() {
        "x86_64" => "amd64",
        "x86" => "x86",
        "aarch64" => "arm64",
        "arm" => "arm",
        _ => "amd64",
    };

    let Some(src) = find_dll(arch) else {
        println!(
            "cargo:warning=wintun.dll не найден (ни в vendor/{arch}/, ни в кэше cargo). \
             Положи его в vendor/{arch}/wintun.dll и пересобери."
        );
        return;
    };

    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rustc-cfg=embedded_wintun");
    println!("cargo:rustc-env=TUNNELSPLIT_WINTUN_EMBED={}", src.display());

    // Копия рядом с exe (target/<profile>/wintun.dll)
    if let Some(dest) = profile_dir().map(|d| d.join("wintun.dll")) {
        if let Err(e) = fs::copy(&src, &dest) {
            println!(
                "cargo:warning=не удалось скопировать wintun.dll в {}: {e}",
                dest.display()
            );
        }
    }

    embed_exe_icon();
}

/// Встраивает иконку приложения в ресурсы `TunnelSplit.exe` (Explorer, alt-tab, ярлык).
/// Иконка рисуется тем же кодом, что и иконка окна/трея (`src/icon.rs`), в нескольких размерах.
fn embed_exe_icon() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let ico = out_dir.join("tunnelsplit.ico");
    if let Err(e) = fs::write(&ico, build_ico()) {
        println!("cargo:warning=не удалось записать {}: {e}", ico.display());
        return;
    }

    let rc = out_dir.join("tunnelsplit-icon.rc");
    let ico_rc = ico.display().to_string().replace('\\', "/");
    let rc_text = format!("1 ICON \"{ico_rc}\"\n");
    if let Err(e) = fs::write(&rc, rc_text) {
        println!("cargo:warning=не удалось записать {}: {e}", rc.display());
        return;
    }

    let res = out_dir.join("tunnelsplit-icon.res");
    let windres = env::var_os("WINDRES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("windres"));
    match std::process::Command::new(&windres)
        .args(["-O", "coff", "-i"])
        .arg(&rc)
        .arg("-o")
        .arg(&res)
        .output()
    {
        Ok(o) if o.status.success() => {
            println!("cargo:rustc-link-arg-bin=TunnelSplit={}", res.display());
        }
        Ok(o) => println!(
            "cargo:warning=windres завершился с ошибкой: {} {}",
            String::from_utf8_lossy(&o.stdout).trim(),
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => println!(
            "cargo:warning=windres не найден ({e}); иконка exe не будет встроена"
        ),
    }
}

/// Размеры, которые Windows показывает в проводнике, панели задач и alt-tab.
const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// Сборка ICO: заголовок, оглавление и DIB-кадры (32 бит RGBA + AND-маска).
fn build_ico() -> Vec<u8> {
    let images: Vec<Vec<u8>> = ICO_SIZES
        .iter()
        .map(|&s| dib_for_ico(s, &icon::icon_rgba_size(s, true)))
        .collect();
    let n = images.len();
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    out.extend_from_slice(&(n as u16).to_le_bytes());
    let mut offset = 6 + 16 * n;
    for (i, img) in images.iter().enumerate() {
        let dim: u8 = if ICO_SIZES[i] >= 256 { 0 } else { ICO_SIZES[i] as u8 };
        out.push(dim);
        out.push(dim);
        out.push(0); // цветов не задаём
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bitcount
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += img.len();
    }
    for img in &images {
        out.extend_from_slice(img);
    }
    out
}

fn dib_for_ico(size: u32, rgba: &[u8]) -> Vec<u8> {
    let n = size as usize;
    let stride = ((n + 31) / 32) * 4;
    let mut v = Vec::with_capacity(40 + n * n * 4 + stride * n);
    v.extend_from_slice(&40u32.to_le_bytes()); // biSize
    v.extend_from_slice(&(n as i32).to_le_bytes()); // biWidth
    v.extend_from_slice(&((n * 2) as i32).to_le_bytes()); // biHeight: XOR + AND
    v.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    v.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    v.extend_from_slice(&0u32.to_le_bytes()); // biCompression: BI_RGB
    v.extend_from_slice(&0u32.to_le_bytes()); // biSizeImage
    v.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    v.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    v.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    v.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant
    // XOR-битмап: снизу вверх, BGRA
    for y in (0..n).rev() {
        for x in 0..n {
            let p = (y * n + x) * 4;
            v.push(rgba[p + 2]);
            v.push(rgba[p + 1]);
            v.push(rgba[p]);
            v.push(rgba[p + 3]);
        }
    }
    // AND-маска: 1 бит на пиксель (прозрачность по альфе), строки выровнены на 4 байта
    for y in (0..n).rev() {
        let mut row = vec![0u8; stride];
        for x in 0..n {
            if rgba[(y * n + x) * 4 + 3] < 128 {
                row[x / 8] |= 1 << (7 - (x % 8));
            }
        }
        v.extend_from_slice(&row);
    }
    v
}

/// OUT_DIR = <target>/<profile>/build/<crate>/out → поднимаемся до <target>/<profile>
fn profile_dir() -> Option<PathBuf> {
    let out_dir = PathBuf::from(env::var("OUT_DIR").ok()?);
    out_dir
        .ancestors()
        .find(|a| a.file_name().map(|n| n == "build").unwrap_or(false))
        .and_then(|b| b.parent())
        .map(|p| p.to_path_buf())
}

fn find_dll(arch: &str) -> Option<PathBuf> {
    if let Some(p) = env::var_os("TUNNELSPLIT_WINTUN_DLL").map(PathBuf::from) {
        if p.is_file() {
            return Some(p);
        }
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").ok()?);
    for candidate in [
        manifest_dir.join("vendor").join(arch).join("wintun.dll"),
        manifest_dir.join("vendor").join("wintun.dll"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // Запасной путь: исходники wintun-bindings в кэше cargo.
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".cargo")))
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cargo")))?;
    let src = cargo_home.join("registry").join("src");
    let mut best: Option<(Vec<u32>, PathBuf)> = None;

    for registry in fs::read_dir(&src).ok()?.flatten() {
        let Ok(entries) = fs::read_dir(registry.path()) else {
            continue;
        };
        for krate in entries.flatten() {
            let name = krate.file_name().to_string_lossy().to_string();
            let Some(version) = name.strip_prefix("wintun-bindings-") else {
                continue;
            };
            let dll = krate
                .path()
                .join("wintun")
                .join("bin")
                .join(arch)
                .join("wintun.dll");
            if dll.is_file() {
                let ver: Vec<u32> = version.split('.').filter_map(|s| s.parse().ok()).collect();
                if best.as_ref().map(|(b, _)| ver > *b).unwrap_or(true) {
                    best = Some((ver, dll));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}
