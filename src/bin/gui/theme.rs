//! Оформление: цвета, шрифты, иконки и небольшие самодельные виджеты.

use std::f32::consts::{PI, TAU};
use std::fs;
use std::sync::Arc;

use eframe::egui::{
    self, epaint::StrokeKind, vec2, Align2, Color32, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Margin, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, TextStyle, Ui,
};

// ───────────── палитра ─────────────
pub const BG: Color32 = Color32::from_rgb(0x0D, 0x11, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x15, 0x1A, 0x21);
pub const SURFACE_2: Color32 = Color32::from_rgb(0x1C, 0x23, 0x2C);
pub const BORDER: Color32 = Color32::from_rgb(0x2A, 0x33, 0x3E);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEC, 0xF2);
pub const MUTED: Color32 = Color32::from_rgb(0x8B, 0x96, 0xA5);
pub const ACCENT: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x04, 0x26, 0x1A);
pub const VPN: Color32 = Color32::from_rgb(0x60, 0xA5, 0xFA);
pub const DIRECT: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const WARN: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
pub const ERROR: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

// ───────────── установка темы ─────────────

fn load_first(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|p| fs::read(p).ok())
}

pub fn install(ctx: &egui::Context) {
    // Шрифты: системный Segoe UI/Consolas (в них есть кириллица), встроенные — как запасные.
    let mut fonts = FontDefinitions::default();
    if let Some(bytes) = load_first(&[
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]) {
        fonts
            .font_data
            .insert("ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "ui".to_owned());
    }
    if let Some(bytes) = load_first(&[
        r"C:\Windows\Fonts\consola.ttf",
        r"C:\Windows\Fonts\cour.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ]) {
        fonts
            .font_data
            .insert("mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "mono".to_owned());
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::ThemePreference::Dark);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = Color32::from_rgb(0x10, 0x15, 0x1B);
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = VPN;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.30);
    v.selection.stroke = Stroke::new(1.5, ACCENT);
    v.window_stroke = Stroke::new(1.0, BORDER);

    let radius = CornerRadius::same(10);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.bg_fill = SURFACE_2;
    v.widgets.inactive.weak_bg_fill = SURFACE_2;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x25, 0x2E, 0x39);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x25, 0x2E, 0x39);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x3A, 0x46, 0x54));
    v.widgets.active.bg_fill = Color32::from_rgb(0x2C, 0x37, 0x44);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x2C, 0x37, 0x44);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.5, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(14.0, 8.0);
        s.spacing.interact_size.y = 34.0;
    });
}

// ───────────── иконки ─────────────

#[derive(Clone, Copy)]
pub enum Icon {
    Power,
    Log,
    Globe,
    Close,
}

/// Рисует иконку в квадрате со стороной `size` вокруг `c`.
pub fn paint_icon(p: &Painter, icon: Icon, c: Pos2, size: f32, color: Color32) {
    let s = size / 2.0;
    let w = (size * 0.09).max(1.6);
    let stroke = Stroke::new(w, color);
    let cap = |pos: Pos2| p.circle_filled(pos, w / 2.0, color);

    match icon {
        Icon::Power => {
            let r = s * 0.66;
            let gap = 40f32.to_radians();
            let (a0, a1) = (-PI / 2.0 + gap, -PI / 2.0 + TAU - gap);
            let pts: Vec<Pos2> = (0..=40)
                .map(|i| {
                    let a = a0 + (a1 - a0) * (i as f32 / 40.0);
                    c + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            cap(pts[0]);
            cap(pts[pts.len() - 1]);
            p.add(Shape::line(pts, stroke));
            let (top, mid) = (c + vec2(0.0, -s * 0.82), c + vec2(0.0, -s * 0.06));
            p.line_segment([top, mid], stroke);
            cap(top);
            cap(mid);
        }
        Icon::Log => {
            for (i, y) in [-0.5f32, 0.0, 0.5].iter().enumerate() {
                let y = c.y + y * s * 1.2;
                let x0 = c.x - s * 0.15;
                p.circle_filled(Pos2::new(c.x - s * 0.72, y), w * 0.75, color);
                let x1 = c.x + s * if i == 1 { 0.62 } else { 0.8 };
                p.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], stroke);
                cap(Pos2::new(x0, y));
                cap(Pos2::new(x1, y));
            }
        }
        Icon::Globe => {
            let r = s * 0.82;
            p.circle_stroke(c, r, stroke);
            let meridian: Vec<Pos2> = (0..=36)
                .map(|i| {
                    let t = TAU * i as f32 / 36.0;
                    c + vec2(r * 0.42 * t.cos(), r * t.sin())
                })
                .collect();
            p.add(Shape::line(meridian, stroke));
            p.line_segment([c + vec2(-r, 0.0), c + vec2(r, 0.0)], stroke);
            for k in [-0.5f32, 0.5] {
                let half = (1.0 - k * k).sqrt() * r;
                p.line_segment(
                    [c + vec2(-half, k * r), c + vec2(half, k * r)],
                    Stroke::new(w * 0.8, color),
                );
            }
        }
        Icon::Close => {
            let d = s * 0.5;
            p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], stroke);
            p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], stroke);
            cap(c + vec2(-d, -d));
            cap(c + vec2(d, d));
            cap(c + vec2(-d, d));
            cap(c + vec2(d, -d));
        }
    }
}

// ───────────── контейнеры и текст ─────────────

/// Карточка с рамкой.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui)
        })
        .inner
}

/// Тонкий разделитель внутри карточки.
pub fn divider(ui: &mut Ui) {
    ui.add(egui::Separator::default().spacing(2.0));
}

/// Карточка-предупреждение с цветной рамкой.
pub fn notice<R>(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(24.0).strong());
}

pub fn muted(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(MUTED)
}

pub fn small_muted(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(MUTED).size(12.5)
}

/// Заголовок группы настроек: «ЧЕРЕЗ ТУННЕЛЬ», «ПРЯМОЕ ПОДКЛЮЧЕНИЕ» и т.п.
pub fn section_label(ui: &mut Ui, text: &str, dot: Option<Color32>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(c) = dot {
            let (rect, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.5, c);
        }
        ui.label(
            egui::RichText::new(text.to_uppercase())
                .size(12.5)
                .strong()
                .color(MUTED),
        );
    });
}

// ───────────── кнопки ─────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Danger,
    Ghost,
}

/// Широкая кнопка. Возвращает `Response`; при `enabled = false` не реагирует на клики.
pub fn button(ui: &mut Ui, text: &str, kind: BtnKind, enabled: bool) -> Response {
    let size = vec2(ui.available_width(), 50.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled { Sense::click() } else { Sense::hover() },
    );
    paint_button(ui, rect, &resp, text, kind, enabled, 15.5);
    resp
}

/// Кнопка меньшего размера (по ширине текста).
pub fn small_button(ui: &mut Ui, text: &str, kind: BtnKind, enabled: bool) -> Response {
    let font = FontId::new(14.0, FontFamily::Proportional);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE);
    let size = vec2(galley.size().x + 28.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled { Sense::click() } else { Sense::hover() },
    );
    paint_button(ui, rect, &resp, text, kind, enabled, 14.0);
    resp
}

fn paint_button(
    ui: &Ui,
    rect: Rect,
    resp: &Response,
    text: &str,
    kind: BtnKind,
    enabled: bool,
    font_size: f32,
) {
    let hover = resp.hovered() && enabled;
    let pressed = resp.is_pointer_button_down_on() && enabled;
    let (mut fill, stroke, mut fg) = match kind {
        BtnKind::Primary => (ACCENT, Stroke::NONE, ON_ACCENT),
        BtnKind::Danger => (
            ERROR.gamma_multiply(0.12),
            Stroke::new(1.5, ERROR.gamma_multiply(0.8)),
            ERROR,
        ),
        BtnKind::Ghost => (SURFACE_2, Stroke::new(1.0, BORDER), TEXT),
    };
    if hover {
        fill = fill.lerp_to_gamma(Color32::WHITE, if kind == BtnKind::Primary { 0.12 } else { 0.06 });
    }
    if pressed {
        fill = fill.lerp_to_gamma(Color32::BLACK, 0.12);
    }
    if !enabled {
        fill = fill.gamma_multiply(0.45);
        fg = fg.gamma_multiply(0.55);
    }
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(12), fill, stroke, StrokeKind::Inside);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::new(font_size, FontFamily::Proportional),
        fg,
    );
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// Круглая кнопка-крестик для удаления строки.
pub fn close_button(ui: &mut Ui) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let hover = resp.hovered();
    if hover {
        ui.painter()
            .circle_filled(rect.center(), 14.0, ERROR.gamma_multiply(0.18));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(
        ui.painter(),
        Icon::Close,
        rect.center(),
        16.0,
        if hover { ERROR } else { MUTED },
    );
    resp.on_hover_text("Удалить")
}

// ───────────── переключатель ─────────────

/// Сегментный переключатель. Возвращает true, если значение изменилось.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, items: &[(T, &str)]) -> bool {
    let size = vec2(ui.available_width(), 44.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(12),
        Color32::from_rgb(0x10, 0x15, 0x1B),
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let n = items.len() as f32;
    let seg_w = (rect.width() - 8.0) / n;
    let mut changed = false;
    for (i, (value, label)) in items.iter().enumerate() {
        let seg = Rect::from_min_size(
            rect.min + vec2(4.0 + seg_w * i as f32, 4.0),
            vec2(seg_w, rect.height() - 8.0),
        );
        let resp = ui.interact(seg, ui.scope_id().with(("seg", i)), Sense::click());
        let selected = *current == *value;
        let p = ui.painter();
        if selected {
            p.rect(
                seg,
                CornerRadius::same(9),
                ACCENT.gamma_multiply(0.16),
                Stroke::new(1.2, ACCENT.gamma_multiply(0.8)),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            p.rect_filled(seg, CornerRadius::same(9), Color32::from_white_alpha(8));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        ui.painter().text(
            seg.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::new(14.5, FontFamily::Proportional),
            if selected { ACCENT } else { MUTED },
        );
        if resp.clicked() && !selected {
            *current = *value;
            changed = true;
        }
    }
    changed
}

// ───────────── вкладки снизу ─────────────

/// Нижняя панель вкладок. Возвращает индекс нажатой вкладки.
pub fn tab_bar(ui: &mut Ui, tabs: &[(Icon, &str)], selected: usize) -> Option<usize> {
    let height = 64.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let w = rect.width() / tabs.len() as f32;
    let mut clicked = None;
    for (i, (icon, label)) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(w * i as f32, 0.0), vec2(w, height));
        let resp = ui.interact(r, ui.scope_id().with(("tab", i)), Sense::click());
        let active = i == selected;
        let color = if active {
            ACCENT
        } else if resp.hovered() {
            TEXT
        } else {
            MUTED
        };
        let p = ui.painter();
        if active {
            let bar = Rect::from_center_size(
                Pos2::new(r.center().x, r.top() + 1.5),
                vec2(36.0, 3.0),
            );
            p.rect_filled(bar, CornerRadius::same(2), ACCENT);
        }
        paint_icon(p, *icon, Pos2::new(r.center().x, r.top() + 24.0), 22.0, color);
        p.text(
            Pos2::new(r.center().x, r.top() + 46.0),
            Align2::CENTER_CENTER,
            *label,
            FontId::new(12.5, FontFamily::Proportional),
            color,
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

// ───────────── «шар» состояния ─────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OrbState {
    Off,
    Busy,
    On,
}

/// Большая круглая кнопка/индикатор. `time` — секунды для анимации.
pub fn orb(ui: &mut Ui, state: OrbState, time: f64, clickable: bool) -> Response {
    let side = 176.0;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), side),
        if clickable { Sense::click() } else { Sense::hover() },
    );
    let c = rect.center();
    let core_r = 58.0;
    let hover = resp.hovered() && clickable;
    let p = ui.painter();
    let t = time as f32;

    match state {
        OrbState::Off => {
            p.circle_stroke(c, core_r + 16.0, Stroke::new(1.5, BORDER.gamma_multiply(0.7)));
            let fill = if hover { Color32::from_rgb(0x23, 0x2C, 0x37) } else { SURFACE_2 };
            p.circle_filled(c, core_r, fill);
            p.circle_stroke(
                c,
                core_r,
                Stroke::new(2.0, if hover { Color32::from_rgb(0x4A, 0x58, 0x68) } else { BORDER }),
            );
            paint_icon(p, Icon::Power, c, 52.0, if hover { TEXT } else { MUTED });
        }
        OrbState::Busy => {
            p.circle_stroke(c, core_r + 14.0, Stroke::new(1.5, BORDER.gamma_multiply(0.7)));
            p.circle_filled(c, core_r, SURFACE_2);
            p.circle_stroke(c, core_r, Stroke::new(2.0, BORDER));
            // вращающаяся дуга
            let start = t * 3.2;
            let sweep = 1.7 + 0.5 * (t * 1.6).sin();
            let r = core_r + 14.0;
            let pts: Vec<Pos2> = (0..=48)
                .map(|i| {
                    let a = start + sweep * (i as f32 / 48.0);
                    c + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            p.add(Shape::line(pts, Stroke::new(4.0, VPN)));
            paint_icon(p, Icon::Power, c, 52.0, VPN);
        }
        OrbState::On => {
            let pulse = 0.5 + 0.5 * (t * 1.8).sin();
            p.circle_filled(c, core_r + 30.0 + 3.0 * pulse, ACCENT.gamma_multiply(0.05));
            p.circle_filled(c, core_r + 19.0 + 2.0 * pulse, ACCENT.gamma_multiply(0.09));
            p.circle_filled(c, core_r + 9.0, ACCENT.gamma_multiply(0.14));
            p.circle_filled(
                c,
                core_r,
                if hover { Color32::from_rgb(0x12, 0x45, 0x35) } else { Color32::from_rgb(0x0F, 0x3A, 0x2C) },
            );
            p.circle_stroke(c, core_r, Stroke::new(3.0, ACCENT));
            paint_icon(p, Icon::Power, c, 52.0, ACCENT);
        }
    }
    if hover {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Маленькая цветная «таблетка» с текстом.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    let font = FontId::new(12.5, FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), color);
    let size = galley.size() + vec2(16.0, 6.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), color.gamma_multiply(0.15));
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}
