//! Оформление: палитра, шрифты, иконки и базовые элементы интерфейса.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use eframe::egui::{
    self, epaint::StrokeKind, pos2, vec2, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon,
    FontData, FontDefinitions, FontFamily, FontId, Frame, Layout, Margin, Painter, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, TextStyle, TextureHandle, TextureOptions, Ui,
    UiBuilder, Vec2,
};

// ───────────── палитра ─────────────
pub const BG: Color32 = Color32::from_rgb(0x0B, 0x0D, 0x0F);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x10, 0x13, 0x16);
pub const SURFACE: Color32 = Color32::from_rgb(0x14, 0x17, 0x1B);
pub const SURFACE_2: Color32 = Color32::from_rgb(0x1B, 0x20, 0x25);
pub const SURFACE_3: Color32 = Color32::from_rgb(0x25, 0x2B, 0x31);
pub const INPUT_BG: Color32 = Color32::from_rgb(0x0F, 0x12, 0x15);
pub const BORDER: Color32 = Color32::from_rgb(0x22, 0x27, 0x2C);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x30, 0x37, 0x3E);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF4, 0xF5);
pub const TEXT_2: Color32 = Color32::from_rgb(0xA8, 0xB0, 0xB8);
pub const MUTED: Color32 = Color32::from_rgb(0x76, 0x7F, 0x88);
pub const ACCENT: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x4D, 0xE2, 0xAF);
pub const ACCENT_PRESS: Color32 = Color32::from_rgb(0x2A, 0xBA, 0x86);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x04, 0x24, 0x18);
pub const VPN: Color32 = Color32::from_rgb(0x60, 0xA5, 0xFA);
pub const DIRECT: Color32 = Color32::from_rgb(0xF5, 0xA5, 0x24);
pub const WARN: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
pub const ERROR: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

pub const WIN_RADIUS: u8 = 14;
pub const RADIUS_CARD: u8 = 16;
pub const RADIUS_CTRL: u8 = 10;

/// Непрозрачный цвет с заданной альфой (корректно премультиплицируется).
pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}
pub fn white(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

// ───────────── шрифты ─────────────

const F_REG: &str = "golos-reg";
const F_MED: &str = "golos-med";
const F_SEMI: &str = "golos-semi";
const F_MONO: &str = "jb-mono";

fn fam(name: &'static str) -> FontFamily {
    FontFamily::Name(Arc::from(name))
}
pub fn f_reg(size: f32) -> FontId {
    FontId::new(size, fam(F_REG))
}
pub fn f_med(size: f32) -> FontId {
    FontId::new(size, fam(F_MED))
}
pub fn f_semi(size: f32) -> FontId {
    FontId::new(size, fam(F_SEMI))
}
pub fn f_mono(size: f32) -> FontId {
    FontId::new(size, fam(F_MONO))
}

pub fn t_reg(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into()).font(f_reg(size)).color(color)
}
pub fn t_med(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into()).font(f_med(size)).color(color)
}
pub fn t_semi(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into()).font(f_semi(size)).color(color)
}
pub fn t_mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text.into()).font(f_mono(size)).color(color)
}

// ───────────── установка темы ─────────────

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let faces: [(&str, &'static [u8]); 4] = [
        (F_REG, include_bytes!("../../../assets/fonts/GolosText-Regular.ttf")),
        (F_MED, include_bytes!("../../../assets/fonts/GolosText-Medium.ttf")),
        (F_SEMI, include_bytes!("../../../assets/fonts/GolosText-SemiBold.ttf")),
        (F_MONO, include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf")),
    ];
    for (name, bytes) in faces {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }
    for name in [F_REG, F_MED, F_SEMI, F_MONO] {
        let mut fallback: Vec<String> = vec![name.to_owned()];
        if name.starts_with("jb-") {
            fallback.push(F_REG.to_owned());
        }
        fonts.families.insert(fam(name), fallback);
    }
    fonts
        .families
        .insert(FontFamily::Proportional, vec![F_REG.to_owned()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec![F_MONO.to_owned(), F_REG.to_owned()]);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::ThemePreference::Dark);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = Color32::from_rgb(0x1F, 0x24, 0x29);
    v.window_stroke = Stroke::new(1.0, BORDER_STRONG);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = INPUT_BG;
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = alpha(ACCENT, 64);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };
    let radius = CornerRadius::same(RADIUS_CTRL);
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
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_2);
    v.widgets.inactive.bg_fill = SURFACE_3;
    v.widgets.inactive.weak_bg_fill = SURFACE_2;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    v.widgets.hovered.bg_fill = SURFACE_3;
    v.widgets.hovered.weak_bg_fill = SURFACE_3;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    v.widgets.active.bg_fill = SURFACE_3;
    v.widgets.active.weak_bg_fill = SURFACE_3;
    v.widgets.active.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    ctx.set_visuals(v);

    ctx.global_style_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, f_semi(24.0)),
            (TextStyle::Body, f_reg(14.0)),
            (TextStyle::Button, f_med(14.0)),
            (TextStyle::Small, f_reg(12.0)),
            (TextStyle::Monospace, f_mono(12.5)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.window_margin = Margin::same(0);
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.tooltip_width = 300.0;
    });
    ctx.options_mut(|o| {
        o.input_options.line_scroll_speed = 100.0;
    });

    init_icons(ctx);
}

// ───────────── иконки (Phosphor Regular) ─────────────

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Power,
    Globe,
    ListBullets,
    GearSix,
    X,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Plus,
    Trash,
    Upload,
    FolderOpen,
    FileText,
    WarningCircle,
    Info,
    Check,
    CheckCircle,
    Copy,
    CaretRight,
    CaretDown,
    Lock,
    ArrowClockwise,
    Eye,
    Sliders,
    Signpost,
}

const ICON_PX: usize = 64;

impl Icon {
    const ALL: [Icon; 25] = [
        Icon::Power,
        Icon::Globe,
        Icon::ListBullets,
        Icon::GearSix,
        Icon::X,
        Icon::ArrowRight,
        Icon::ArrowUp,
        Icon::ArrowDown,
        Icon::Plus,
        Icon::Trash,
        Icon::Upload,
        Icon::FolderOpen,
        Icon::FileText,
        Icon::WarningCircle,
        Icon::Info,
        Icon::Check,
        Icon::CheckCircle,
        Icon::Copy,
        Icon::CaretRight,
        Icon::CaretDown,
        Icon::Lock,
        Icon::ArrowClockwise,
        Icon::Eye,
        Icon::Sliders,
        Icon::Signpost,
    ];

    fn name(self) -> &'static str {
        match self {
            Icon::Power => "power",
            Icon::Globe => "globe",
            Icon::ListBullets => "list-bullets",
            Icon::GearSix => "gear-six",
            Icon::X => "x",
            Icon::ArrowRight => "arrow-right",
            Icon::ArrowUp => "arrow-up",
            Icon::ArrowDown => "arrow-down",
            Icon::Plus => "plus",
            Icon::Trash => "trash",
            Icon::Upload => "upload-simple",
            Icon::FolderOpen => "folder-open",
            Icon::FileText => "file-text",
            Icon::WarningCircle => "warning-circle",
            Icon::Info => "info",
            Icon::Check => "check",
            Icon::CheckCircle => "check-circle",
            Icon::Copy => "copy",
            Icon::CaretRight => "caret-right",
            Icon::CaretDown => "caret-down",
            Icon::Lock => "lock-simple",
            Icon::ArrowClockwise => "arrow-clockwise",
            Icon::Eye => "eye",
            Icon::Sliders => "sliders-horizontal",
            Icon::Signpost => "signpost",
        }
    }

    fn alpha(self) -> &'static [u8] {
        match self {
            Icon::Power => include_bytes!("icons/power.a8"),
            Icon::Globe => include_bytes!("icons/globe.a8"),
            Icon::ListBullets => include_bytes!("icons/list-bullets.a8"),
            Icon::GearSix => include_bytes!("icons/gear-six.a8"),
            Icon::X => include_bytes!("icons/x.a8"),
            Icon::ArrowRight => include_bytes!("icons/arrow-right.a8"),
            Icon::ArrowUp => include_bytes!("icons/arrow-up.a8"),
            Icon::ArrowDown => include_bytes!("icons/arrow-down.a8"),
            Icon::Plus => include_bytes!("icons/plus.a8"),
            Icon::Trash => include_bytes!("icons/trash.a8"),
            Icon::Upload => include_bytes!("icons/upload-simple.a8"),
            Icon::FolderOpen => include_bytes!("icons/folder-open.a8"),
            Icon::FileText => include_bytes!("icons/file-text.a8"),
            Icon::WarningCircle => include_bytes!("icons/warning-circle.a8"),
            Icon::Info => include_bytes!("icons/info.a8"),
            Icon::Check => include_bytes!("icons/check.a8"),
            Icon::CheckCircle => include_bytes!("icons/check-circle.a8"),
            Icon::Copy => include_bytes!("icons/copy.a8"),
            Icon::CaretRight => include_bytes!("icons/caret-right.a8"),
            Icon::CaretDown => include_bytes!("icons/caret-down.a8"),
            Icon::Lock => include_bytes!("icons/lock-simple.a8"),
            Icon::ArrowClockwise => include_bytes!("icons/arrow-clockwise.a8"),
            Icon::Eye => include_bytes!("icons/eye.a8"),
            Icon::Sliders => include_bytes!("icons/sliders-horizontal.a8"),
            Icon::Signpost => include_bytes!("icons/signpost.a8"),
        }
    }
}

static ICONS: OnceLock<HashMap<Icon, TextureHandle>> = OnceLock::new();

fn init_icons(ctx: &egui::Context) {
    let mut map = HashMap::new();
    for icon in Icon::ALL {
        let bytes = icon.alpha();
        let pixels: Vec<Color32> = bytes
            .iter()
            .map(|&a| Color32::from_rgba_unmultiplied(255, 255, 255, a))
            .collect();
        let img = ColorImage::new([ICON_PX, ICON_PX], pixels);
        let tex = ctx.load_texture(format!("icon-{}", icon.name()), img, TextureOptions::LINEAR);
        map.insert(icon, tex);
    }
    let _ = ICONS.set(map);
}

/// Рисует иконку в квадрате `rect`, окрашивая её в `color`.
pub fn paint_icon(p: &Painter, icon: Icon, rect: Rect, color: Color32) {
    if let Some(tex) = ICONS.get().and_then(|m| m.get(&icon)) {
        p.image(
            tex.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            color,
        );
    }
}

/// Иконка по центру прямоугольника, вписанная квадратом `size`.
pub fn paint_icon_centered(p: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let rect = Rect::from_center_size(center, vec2(size, size));
    paint_icon(p, icon, rect, color);
}

/// Иконка в потоке (занимает квадрат `size`).
pub fn icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_icon(ui.painter(), icon, rect, color);
    resp
}

// ───────────── поверхности и карточки ─────────────

/// Карточка со стандартными параметрами: тёмная поверхность, тонкая обводка, радиус 16.
pub fn card(pad: f32) -> Frame {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::same(pad as i8))
}

/// Карточка фиксированного размера: содержимое всегда раскладывается сверху вниз,
/// независимо от того, в каком контейнере стоит карточка.
pub fn card_sized(ui: &mut Ui, w: f32, h: f32, pad: f32, add: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CARD),
        SURFACE,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(pad);
    let mut c = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    add(&mut c);
}

/// Карточка без обводки (для вложенных блоков внутри листов и алертов).
pub fn plain_card(fill: Color32, radius: u8, pad: f32) -> Frame {
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(Margin::same(pad as i8))
}

// ───────────── кнопки ─────────────

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Secondary,
    Ghost,
    #[allow(dead_code)]
    Danger,
}

/// Кнопка с текстом и необязательной иконкой. Высота 36, радиус 10.
pub fn button(ui: &mut Ui, text: &str, icon: Option<Icon>, kind: BtnKind, enabled: bool) -> Response {
    button_sized(ui, text, icon, kind, enabled, 36.0)
}

pub fn button_sized(
    ui: &mut Ui,
    text: &str,
    icon: Option<Icon>,
    kind: BtnKind,
    enabled: bool,
    height: f32,
) -> Response {
    let font = f_med(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let icon_size = 16.0;
    let gap = if icon.is_some() && !text.is_empty() { 8.0 } else { 0.0 };
    let content_w = galley.size().x + if icon.is_some() { icon_size + gap } else { 0.0 };
    let width = (content_w + 28.0).max(36.0);
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    paint_button(ui, rect, &resp, &galley, icon, icon_size, gap, kind, enabled, height);
    resp
}

/// Компактная кнопка: высота 30, шрифт 13, отступы 10.
pub fn button_sm(
    ui: &mut Ui,
    text: &str,
    icon: Option<Icon>,
    kind: BtnKind,
    enabled: bool,
) -> Response {
    let font = f_med(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let icon_size = 15.0;
    let gap = if icon.is_some() && !text.is_empty() { 6.0 } else { 0.0 };
    let content_w = galley.size().x + if icon.is_some() { icon_size + gap } else { 0.0 };
    let width = (content_w + 20.0).max(30.0);
    let height = 30.0;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    paint_button(ui, rect, &resp, &galley, icon, icon_size, gap, kind, enabled, height);
    resp
}

#[allow(clippy::too_many_arguments)]
fn paint_button(
    ui: &Ui,
    rect: Rect,
    resp: &Response,
    galley: &std::sync::Arc<egui::Galley>,
    icon_opt: Option<Icon>,
    icon_size: f32,
    gap: f32,
    kind: BtnKind,
    enabled: bool,
    height: f32,
) {
    let ctx = ui.ctx();
    let hovered = resp.hovered() && enabled;
    let pressed = resp.is_pointer_button_down_on() && enabled;
    let t = ctx.animate_bool_with_time(resp.id.with("hov"), hovered, 0.10);

    let (mut fill, mut stroke_c, mut fg, stroke_w) = match kind {
        BtnKind::Primary => (ACCENT, Color32::TRANSPARENT, ON_ACCENT, 0.0),
        BtnKind::Secondary => (SURFACE_2, BORDER_STRONG, TEXT, 1.0),
        BtnKind::Ghost => (Color32::TRANSPARENT, Color32::TRANSPARENT, TEXT_2, 0.0),
        BtnKind::Danger => (alpha(ERROR, 16), alpha(ERROR, 72), ERROR, 1.0),
    };
    let hover_effect = match kind {
        BtnKind::Primary => ACCENT_HOVER,
        BtnKind::Secondary => SURFACE_3,
        BtnKind::Ghost => white(16),
        BtnKind::Danger => alpha(ERROR, 34),
    };
    fill = mix(fill, hover_effect, t);
    if kind == BtnKind::Ghost {
        fg = mix(TEXT_2, TEXT, t);
    }
    if kind == BtnKind::Secondary {
        stroke_c = mix(BORDER_STRONG, Color32::from_rgb(0x3E, 0x47, 0x50), t);
    }
    if pressed {
        fill = match kind {
            BtnKind::Primary => ACCENT_PRESS,
            BtnKind::Secondary => Color32::from_rgb(0x2D, 0x34, 0x3B),
            BtnKind::Ghost => white(26),
            BtnKind::Danger => alpha(ERROR, 54),
        };
    }
    if !enabled {
        match kind {
            BtnKind::Primary => {
                fill = mix(SURFACE_2, ACCENT, 0.12);
                fg = MUTED;
            }
            BtnKind::Secondary => {
                fill = SURFACE;
                stroke_c = BORDER;
                fg = MUTED;
            }
            BtnKind::Ghost => {
                fill = Color32::TRANSPARENT;
                fg = alpha(MUTED, 150);
            }
            BtnKind::Danger => {
                fill = alpha(ERROR, 8);
                stroke_c = alpha(ERROR, 30);
                fg = alpha(ERROR, 90);
            }
        }
    }

    let p = ui.painter();
    let radius = if height <= 32.0 { 9 } else { 10 };
    if fill != Color32::TRANSPARENT {
        p.rect(
            rect,
            CornerRadius::same(radius),
            fill,
            if stroke_w > 0.0 {
                Stroke::new(stroke_w, stroke_c)
            } else {
                Stroke::NONE
            },
            StrokeKind::Inside,
        );
    }
    let content_w = galley.size().x
        + if icon_opt.is_some() {
            icon_size + gap
        } else {
            0.0
        };
    let start_x = rect.center().x - content_w / 2.0;
    let mut text_x = start_x;
    if let Some(icon) = icon_opt {
        let ir = Rect::from_center_size(
            pos2(start_x + icon_size / 2.0, rect.center().y),
            vec2(icon_size, icon_size),
        );
        paint_icon(p, icon, ir, fg);
        text_x += icon_size + gap;
    }
    let text_color = if kind == BtnKind::Primary && enabled && pressed {
        ON_ACCENT
    } else {
        fg
    };
    p.galley(
        pos2(text_x, rect.center().y - galley.size().y / 2.0),
        galley.clone(),
        text_color,
    );
    if hovered {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
}

/// Квадратная кнопка-иконка. Возвращает Response; фон при наведении — `hover_bg`.
#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    size: Vec2,
    glyph: f32,
    color: Color32,
    hover_color: Color32,
    hover_bg: Color32,
    enabled: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let ctx = ui.ctx();
    let t = ctx.animate_bool_with_time(resp.id.with("hov"), resp.hovered() && enabled, 0.10);
    let p = ui.painter();
    if t > 0.0 {
        let a = (t * hover_bg.a() as f32).round().clamp(0.0, 255.0) as u8;
        p.rect_filled(rect, CornerRadius::same(8), alpha(hover_bg, a));
    }
    let pressed = resp.is_pointer_button_down_on();
    let col = if !enabled {
        alpha(color, 110)
    } else if pressed {
        hover_color
    } else {
        mix(color, hover_color, t)
    };
    paint_icon_centered(p, icon, rect.center(), glyph, col);
    if resp.hovered() && enabled {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

// ───────────── поля ввода ─────────────

pub struct InputOut {
    pub resp: Response,
    pub submitted: bool,
    pub action: bool,
}

/// Однострочное поле ввода в собственной рамке.
/// `action` — необязательная иконка-кнопка внутри поля справа (например, «+»).
#[allow(clippy::too_many_arguments)]
pub fn text_input(
    ui: &mut Ui,
    id_salt: &str,
    value: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    error: bool,
    action: Option<Icon>,
    action_enabled: bool,
) -> InputOut {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let te_id = ui.make_persistent_id((id_salt, "te"));
    let right_pad = if action.is_some() { 42.0 } else { 12.0 };
    let inner = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top()),
        pos2(rect.right() - right_pad, rect.bottom()),
    );
    // Фон и базовая рамка рисуются ДО текста, иначе перекроют содержимое поля.
    let border = if error {
        alpha(ERROR, 170)
    } else {
        white(22)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CTRL),
        INPUT_BG,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let te = egui::TextEdit::singleline(value)
        .id(te_id)
        .frame(Frame::new())
        .margin(Margin::symmetric(0, 0))
        .font(f_reg(14.0))
        .text_color(TEXT)
        .hint_text(RichText::new(hint).font(f_reg(14.0)).color(MUTED))
        .desired_width(inner.width())
        .align(egui::Align2::LEFT_CENTER);
    let resp = child
        .add_sized([inner.width(), height], te)
        .on_hover_cursor(CursorIcon::Text);
    let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

    let mut action_clicked = false;
    if let Some(ic) = action {
        let br = Rect::from_center_size(
            pos2(rect.right() - 21.0, rect.center().y),
            vec2(28.0, height - 10.0),
        );
        let ar = ui.interact(br, ui.make_persistent_id((id_salt, "act")), if action_enabled { Sense::click() } else { Sense::hover() });
        let ht = ui
            .ctx()
            .animate_bool_with_time(ar.id.with("h"), ar.hovered() && action_enabled, 0.10);
        let p = ui.painter();
        p.rect(
            br,
            CornerRadius::same(8),
            if action_enabled {
                mix(white(20), ACCENT, ht)
            } else {
                white(10)
            },
            Stroke::NONE,
            StrokeKind::Inside,
        );
        let col = if !action_enabled {
            alpha(MUTED, 140)
        } else {
            mix(TEXT_2, ON_ACCENT, ht)
        };
        paint_icon_centered(p, ic, br.center(), 16.0, col);
        if ar.hovered() && action_enabled {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if ar.clicked() && action_enabled {
            action_clicked = true;
        }
    }

    if resp.has_focus() {
        let p = ui.painter();
        let fcol = if error { ERROR } else { ACCENT };
        p.rect_stroke(
            rect,
            CornerRadius::same(RADIUS_CTRL),
            Stroke::new(1.3, fcol),
            StrokeKind::Inside,
        );
        p.rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(RADIUS_CTRL + 2),
            Stroke::new(2.0, alpha(fcol, 34)),
            StrokeKind::Inside,
        );
    }

    InputOut {
        resp,
        submitted,
        action: action_clicked,
    }
}

// ───────────── выпадающий список ─────────────

/// Обрезает строку по ширине, добавляя многоточие, если она не влезает.
fn fit_text(p: &Painter, text: &str, font: FontId, max_w: f32) -> String {
    if p.layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
        .size()
        .x
        <= max_w
    {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 1 {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if p.layout_no_wrap(candidate.clone(), font.clone(), Color32::PLACEHOLDER)
            .size()
            .x
            <= max_w
        {
            return candidate;
        }
    }
    "…".to_string()
}

/// Выпадающий список в стиле остальных полей формы.
/// `open` — состояние раскрытия (хранится у вызывающего); возвращает индекс выбранного пункта.
#[allow(clippy::too_many_arguments)]
pub fn dropdown(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    height: f32,
    items: &[String],
    active: Option<usize>,
    placeholder: &str,
    open: &mut bool,
) -> Option<usize> {
    let has_items = !items.is_empty();
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, height),
        if has_items { Sense::click() } else { Sense::hover() },
    );
    let hovered = resp.hovered() && has_items;
    let ht = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hov"), hovered, 0.10);
    let p = ui.painter();
    let border = if *open && has_items {
        ACCENT
    } else {
        mix(white(22), BORDER_STRONG, ht)
    };
    p.rect(
        rect,
        CornerRadius::same(RADIUS_CTRL),
        mix(INPUT_BG, SURFACE_2, ht * 0.45),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let current = active.and_then(|i| items.get(i));
    let (text, tcol) = match current {
        Some(t) => (t.as_str(), TEXT),
        None => (placeholder, MUTED),
    };
    let fitted = fit_text(p, text, f_reg(14.0), rect.width() - 12.0 - 34.0);
    p.text(
        pos2(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        fitted,
        f_reg(14.0),
        tcol,
    );
    paint_icon_centered(
        p,
        Icon::CaretDown,
        pos2(rect.right() - 18.0, rect.center().y),
        15.0,
        if *open && has_items { ACCENT } else { TEXT_2 },
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.clicked() && has_items {
        *open = !*open;
    }

    let mut chosen: Option<usize> = None;
    let mut panel_rect: Option<Rect> = None;
    if *open && has_items {
        let ctx = ui.ctx().clone();
        let row_h = 34.0;
        let max_list_h = 220.0;
        let full_h = (items.len() as f32 * (row_h + 2.0) - 2.0 + 8.0)
            .min(max_list_h + 8.0)
            .max(row_h + 8.0);
        // Список рисуется отдельным слоем ПОВЕРХ окна (Area в Order::Tooltip), а не в потоке
        // настроек: иначе его появление сдвигает всё, что ниже, и переключатели «прыгают».
        let screen = ctx.content_rect();
        let gap = 4.0;
        let space_below = (screen.bottom() - rect.bottom() - gap - 8.0).max(0.0);
        let space_above = (rect.top() - screen.top() - gap - 8.0).max(0.0);
        let open_up = space_below < full_h && space_above > space_below;
        let list_h = full_h
            .min(if open_up { space_above } else { space_below })
            .max(row_h + 8.0);
        let pos = if open_up {
            pos2(rect.left(), rect.top() - gap - list_h)
        } else {
            pos2(rect.left(), rect.bottom() + gap)
        };
        egui::Area::new(egui::Id::unique((id_salt, "dropdown_list")))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                let (prect, _) = ui.allocate_exact_size(vec2(width, list_h), Sense::hover());
                panel_rect = Some(prect);
                let p = ui.painter();
                p.rect(
                    prect,
                    CornerRadius::same(RADIUS_CTRL),
                    SURFACE,
                    Stroke::new(1.0, BORDER_STRONG),
                    StrokeKind::Inside,
                );
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .max_rect(prect.shrink2(vec2(4.0, 4.0)))
                        .layout(Layout::top_down(Align::Min)),
                );
                egui::ScrollArea::vertical()
                    .id_salt((id_salt, "list"))
                    .max_height((list_h - 8.0).max(row_h))
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        ui.set_width(width - 8.0);
                        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
                        for (i, item) in items.iter().enumerate() {
                            let (r, ir) = ui
                                .allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                            let is_active = active == Some(i);
                            let ih = ui
                                .ctx()
                                .animate_bool_with_time(ir.id.with("h"), ir.hovered(), 0.08);
                            let p = ui.painter();
                            if is_active {
                                p.rect_filled(
                                    r,
                                    CornerRadius::same(RADIUS_CTRL - 3),
                                    alpha(ACCENT, 20),
                                );
                            } else if ih > 0.0 {
                                p.rect_filled(
                                    r,
                                    CornerRadius::same(RADIUS_CTRL - 3),
                                    white((18.0 * ih) as u8),
                                );
                            }
                            let reserve = if is_active { 30.0 } else { 10.0 };
                            let fitted = fit_text(p, item, f_med(13.5), r.width() - 10.0 - reserve);
                            p.text(
                                pos2(r.left() + 10.0, r.center().y),
                                Align2::LEFT_CENTER,
                                fitted,
                                if is_active { f_med(13.5) } else { f_reg(13.5) },
                                if is_active {
                                    mix(TEXT, ACCENT, 0.35)
                                } else {
                                    TEXT
                                },
                            );
                            if is_active {
                                paint_icon_centered(
                                    p,
                                    Icon::Check,
                                    pos2(r.right() - 15.0, r.center().y),
                                    14.0,
                                    ACCENT,
                                );
                            }
                            if ir.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if ir.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
            });
        if chosen.is_some() {
            *open = false;
        }
    }

    // Клик мимо списка или Esc закрывают его.
    if *open {
        let pressed = ui
            .ctx()
            .input(|i| i.pointer.any_pressed().then(|| i.pointer.latest_pos()).flatten());
        if let Some(pos) = pressed {
            let inside_panel = panel_rect.map(|r| r.contains(pos)).unwrap_or(false);
            if !rect.contains(pos) && !inside_panel {
                *open = false;
            }
        }
        if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
            *open = false;
        }
    }
    chosen
}

// ───────────── сегментный переключатель ─────────────

/// Сегментный переключатель в стиле Coss UI: тёмная дорожка, приподнятый выбранный сегмент.
/// Возвращает true, если значение изменилось.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    width: f32,
    height: f32,
    current: &mut T,
    items: &[(T, &str, Color32)],
) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(RADIUS_CTRL), INPUT_BG);
    let pad = 3.0;
    let n = items.len() as f32;
    let seg_w = (rect.width() - pad * 2.0) / n;
    let mut changed = false;
    for (i, (value, label, dot)) in items.iter().enumerate() {
        let seg = Rect::from_min_size(
            rect.min + vec2(pad + seg_w * i as f32, pad),
            vec2(seg_w, rect.height() - pad * 2.0),
        );
        let resp = ui.interact(seg, ui.make_persistent_id(("seg", &label)), Sense::click());
        let selected = *current == *value;
        let p = ui.painter();
        if selected {
            p.rect(
                seg,
                CornerRadius::same(RADIUS_CTRL - 2),
                SURFACE_3,
                Stroke::new(1.0, white(16)),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            p.rect_filled(seg, CornerRadius::same(RADIUS_CTRL - 2), white(10));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let font = if selected { f_med(13.5) } else { f_reg(13.5) };
        let galley = p.layout_no_wrap((*label).to_owned(), font, Color32::PLACEHOLDER);
        let dot_w = if dot.a() > 0 { 14.0 } else { 0.0 };
        let total = galley.size().x + dot_w;
        let x0 = seg.center().x - total / 2.0;
        if dot.a() > 0 {
            p.circle_filled(pos2(x0 + 3.0, seg.center().y), 3.2, *dot);
        }
        p.galley(
            pos2(x0 + dot_w, seg.center().y - galley.size().y / 2.0),
            galley,
            if selected { TEXT } else { TEXT_2 },
        );
        if resp.clicked() && !selected {
            *current = *value;
            changed = true;
        }
    }
    changed
}

// ───────────── переключатель ─────────────

/// Тумблер 40×24 в стиле Coss UI, с фирменным акцентом во включённом состоянии.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let target = *on;
    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("sw"), target, 0.12);
    let p = ui.painter();
    let track = mix(Color32::from_rgb(0x2B, 0x32, 0x39), ACCENT, t);
    if resp.hovered() {
        p.rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(15),
            Stroke::new(2.0, alpha(ACCENT, 26)),
            StrokeKind::Inside,
        );
    }
    p.rect_filled(rect, CornerRadius::same(12), track);
    let cx = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), t);
    let knob = mix(Color32::from_rgb(0xD5, 0xDA, 0xDF), Color32::WHITE, t);
    p.circle_filled(pos2(cx, rect.center().y + 0.6), 9.0, Color32::from_black_alpha(40));
    p.circle_filled(pos2(cx, rect.center().y), 9.0, knob);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

// ───────────── алерты и плашки ─────────────

/// Встроенное уведомление (Coss Alert): тонированная поверхность, тонкая рамка, иконка.
pub fn alert<R>(
    ui: &mut Ui,
    width: f32,
    color: Color32,
    icon: Icon,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(alpha(color, 14))
        .stroke(Stroke::new(1.0, alpha(color, 70)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            let w = (width - 28.0).max(10.0);
            ui.set_width(w);
            // Ограниченная начальная высота: содержимое растёт по факту, а вложенные
            // горизонтальные ряды не растягиваются на всю оставшуюся высоту экрана.
            ui.allocate_ui_with_layout(
                vec2(w, 34.0),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let (ir, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
                    paint_icon(
                        ui.painter(),
                        icon,
                        Rect::from_min_size(ir.min + vec2(0.0, 1.0), vec2(18.0, 18.0)),
                        color,
                    );
                    add(ui)
                },
            )
            .inner
        })
        .inner
}

/// Маленькая счётчиковая плашка (без рамки).
pub fn badge(ui: &mut Ui, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), f_med(12.0), TEXT_2);
    let size = vec2((galley.size().x + 14.0).max(22.0), 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(10), white(16));
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        TEXT_2,
    );
    resp
}

/// Цветная точка-индикатор в потоке.
pub fn dot(ui: &mut Ui, color: Color32, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().circle_filled(rect.center(), size / 2.0, color);
    resp
}

// ───────────── кривые и фигуры ─────────────

/// Точки кубической кривой Безье.
pub fn bezier(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, steps: usize) -> Vec<Pos2> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            let x = u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x;
            let y = u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y;
            pos2(x, y)
        })
        .collect()
}

/// Ломаная с круглыми концами.
pub fn polyline(p: &Painter, pts: &[Pos2], width: f32, color: Color32) {
    if pts.len() < 2 {
        return;
    }
    p.add(Shape::line(pts.to_vec(), Stroke::new(width, color)));
    p.circle_filled(pts[0], width / 2.0, color);
    p.circle_filled(*pts.last().unwrap(), width / 2.0, color);
}

/// Дуга окружности (для спиннеров).
pub fn arc(p: &Painter, center: Pos2, radius: f32, start: f32, sweep: f32, width: f32, color: Color32) {
    let n = 56;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + sweep * (i as f32 / n as f32);
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    polyline(p, &pts, width, color);
}

/// Скорость вращения спиннера (рад/с).
pub const SPIN_SPEED: f32 = 3.6;
