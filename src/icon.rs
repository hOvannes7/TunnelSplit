//! Иконка TunnelSplit: кольцо с «чёрточкой питания» на тёмном скруглённом фоне.
//! Зелёная — туннель работает, серая — отключено. Общая для окна, трея и ресурса exe.

pub const ICON_SIZE: usize = 64;

/// Иконка 64×64 (RGBA, построчно сверху вниз).
pub fn icon_rgba(connected: bool) -> Vec<u8> {
    icon_rgba_size(ICON_SIZE as u32, connected)
}

/// Иконка произвольного квадратного размера (RGBA).
/// Геометрия задана в координатах 64×64 и масштабируется на любой размер.
pub fn icon_rgba_size(size: u32, connected: bool) -> Vec<u8> {
    let n = size as usize;
    let mut rgba = vec![0u8; n * n * 4];
    let k = 64.0 / n as f32;
    let fg = if connected { (0x34, 0xD3, 0x99) } else { (0x8B, 0x95, 0xA1) };
    for y in 0..n {
        for x in 0..n {
            let lx = (x as f32 + 0.5) * k - 32.0;
            let ly = (y as f32 + 0.5) * k - 32.0;
            let d = (lx * lx + ly * ly).sqrt();
            let ang = ly.atan2(lx); // вверх = -pi/2
            let from_top = (ang + std::f32::consts::FRAC_PI_2).abs();
            let in_gap = from_top < 0.62;
            let ring = (d - 19.0).abs() < 3.4 && !in_gap;
            let bar = lx.abs() < 3.4 && ly < 2.0 && ly > -25.0;
            // скруглённый квадрат
            let (ax, ay) = (lx.abs() - 19.5, ly.abs() - 19.5);
            let bg = (ax.max(0.0).powi(2) + ay.max(0.0).powi(2)).sqrt() < 12.0;
            let px = (y * n + x) * 4;
            let (r, g, b, a) = if ring || bar {
                (fg.0, fg.1, fg.2, 255)
            } else if bg {
                (0x15, 0x1A, 0x21, 255)
            } else {
                (0, 0, 0, 0)
            };
            rgba[px..px + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    rgba
}
