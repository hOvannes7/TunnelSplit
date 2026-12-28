//! Содержимое экранов «Подключение» и «Сайты», а также выдвижных панелей «Настройки» и «Журнал».

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, CornerRadius, Label, Layout, Rect,
    ScrollArea, Stroke, TextFormat, Ui,
};
use tunnelsplit::rules::{parse_pattern, Pattern, Route, SplitMode};
use tunnelsplit::tunnel::Level;

use super::engine::Conn;
use super::theme::{self, BtnKind, Icon};
use super::{App, Page, Sheet};

// ───────────── мелкие помощники ─────────────

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["Б", "КБ", "МБ", "ГБ"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} Б")
    } else {
        format!("{v:.1} {}", UNITS[i]).replace('.', ",")
    }
}

fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn single_line(s: &str, max: usize) -> String {
    truncate_chars(&s.replace(['\n', '\r'], " "), max)
}

/// Строка «подпись — значение» с выравниванием значения по правому краю.
fn kv_row(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(theme::t_reg(key, 13.0, theme::TEXT_2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(Label::new(theme::t_med(value, 13.5, theme::TEXT)).truncate());
        });
    });
}

/// Компактный показатель: цветная точка, подпись, число.
fn stat_inline(ui: &mut Ui, color: Color32, label: &str, value: usize) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        theme::dot(ui, color, 8.0);
        ui.label(theme::t_reg(label, 13.0, theme::TEXT_2));
        ui.label(theme::t_semi(value.to_string(), 14.5, theme::TEXT));
    });
}

/// Иллюстрация для онбординга: один маршрут делится на два — минимально и симметрично.
fn paint_split_mark(p: &egui::Painter, rect: Rect) {
    let mid = rect.center().y;
    let left = rect.left() + 10.0;
    let right = rect.right() - 10.0;
    let top = rect.top() + 4.0;
    let bottom = rect.bottom() - 4.0;

    let upper = theme::bezier(
        pos2(left, mid),
        pos2(left + 88.0, top),
        pos2(right - 88.0, top),
        pos2(right, mid),
        48,
    );
    let lower = theme::bezier(
        pos2(left, mid),
        pos2(left + 88.0, bottom),
        pos2(right - 88.0, bottom),
        pos2(right, mid),
        48,
    );

    // лёгкая осевая линия между дугами
    let axis = theme::bezier(
        pos2(left, mid),
        pos2(left + 88.0, mid),
        pos2(right - 88.0, mid),
        pos2(right, mid),
        2,
    );
    p.add(egui::Shape::dashed_line(
        &axis,
        Stroke::new(1.0, theme::white(24)),
        5.0,
        6.0,
    ));

    theme::polyline(p, &upper, 2.0, theme::alpha(theme::VPN, 200));
    theme::polyline(p, &lower, 2.0, theme::alpha(theme::DIRECT, 200));

    // входной узел и выходной
    p.circle_filled(pos2(left, mid), 4.0, theme::TEXT_2);
    p.circle_filled(pos2(right, mid), 5.0, theme::ACCENT);

    // полые узлы на вершинах дуг
    let up_mid = upper[upper.len() / 2];
    let lo_mid = lower[lower.len() / 2];
    for (pt, col) in [(up_mid, theme::VPN), (lo_mid, theme::DIRECT)] {
        p.circle_filled(pt, 6.0, theme::SURFACE);
        p.circle_stroke(pt, 5.0, Stroke::new(2.0, col));
    }
    // неподвижные «пакеты» на дугах
    for (idx, col) in [
        (upper.len() * 3 / 10, theme::alpha(theme::VPN, 230)),
        (upper.len() * 7 / 10, theme::alpha(theme::VPN, 230)),
        (lower.len() * 3 / 10, theme::alpha(theme::DIRECT, 230)),
        (lower.len() * 7 / 10, theme::alpha(theme::DIRECT, 230)),
    ] {
        let is_upper = col == theme::alpha(theme::VPN, 230);
        let pt = if is_upper { upper[idx] } else { lower[idx] };
        p.circle_filled(pt, 2.6, col);
    }
}

impl App {
    // ═══════════════════════ ЭКРАН «ПОДКЛЮЧЕНИЕ» ═══════════════════════

    pub(super) fn page_connect(&mut self, ui: &mut Ui) {
        if self.profile.is_none() {
            self.onboarding(ui);
            return;
        }
        ScrollArea::vertical()
            .id_salt("connect_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let w = ui.available_width();
                ui.spacing_mut().item_spacing.y = 0.0;

                if !self.admin {
                    let mut restart = false;
                    let ctx = ui.ctx().clone();
                    theme::alert(ui, w, theme::WARN, Icon::WarningCircle, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(theme::t_med("Нужны права администратора", 14.0, theme::TEXT));
                            ui.add(
                                Label::new(theme::t_reg(
                                    "Без них TunnelSplit не сможет создать сетевой адаптер и изменить маршруты Windows.",
                                    13.0,
                                    theme::TEXT_2,
                                ))
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            if theme::button_sm(
                                ui,
                                "Перезапустить",
                                Some(Icon::ArrowClockwise),
                                BtnKind::Secondary,
                                true,
                            )
                            .clicked()
                            {
                                restart = true;
                            }
                        });
                    });
                    if restart {
                        self.restart_elevated(&ctx);
                    }
                    ui.add_space(14.0);
                }

                if let Some(err) = self.last_error() {
                    let mut open_log = false;
                    let mut dismiss = false;
                    theme::alert(ui, w, theme::ERROR, Icon::WarningCircle, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(theme::t_med("Не удалось подключиться", 14.0, theme::TEXT));
                            ui.add(Label::new(theme::t_reg(err.clone(), 13.0, theme::TEXT_2)).wrap());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            if theme::icon_button(
                                ui,
                                Icon::X,
                                vec2(28.0, 28.0),
                                15.0,
                                theme::TEXT_2,
                                theme::TEXT,
                                theme::white(24),
                                true,
                            )
                            .clicked()
                            {
                                dismiss = true;
                            }
                            if theme::button_sm(ui, "Открыть журнал", None, BtnKind::Secondary, true)
                                .clicked()
                            {
                                open_log = true;
                            }
                        });
                    });
                    if open_log {
                        self.open_sheet(Sheet::Log);
                    }
                    if dismiss {
                        self.clear_error();
                    }
                    ui.add_space(14.0);
                }

                self.hero_card(ui, w);
                ui.add_space(16.0);
                self.mid_cards(ui, w);
                ui.add_space(16.0);
                let remaining = ui.available_height().max(128.0);
                self.events_card(ui, w, remaining);
            });
    }

    /// Большая карточка состояния с круглой кнопкой питания.
    fn hero_card(&mut self, ui: &mut Ui, w: f32) {
        let h = 228.0;
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), egui::Sense::hover());
        let conn = self.conn();
        let t = self.started.elapsed().as_secs_f32();

        ui.painter().rect(
            rect,
            CornerRadius::same(theme::RADIUS_CARD),
            theme::SURFACE,
            Stroke::new(1.0, theme::BORDER),
            egui::epaint::StrokeKind::Inside,
        );

        let inner = rect.shrink2(vec2(28.0, 24.0));
        let left = inner.left();
        let top = inner.top();

        // Круглая кнопка справа
        let orb_c = pos2(inner.right() - 86.0, inner.center().y - 6.0);
        let caption_y = inner.bottom() - 8.0;
        let hit = Rect::from_min_max(
            pos2(orb_c.x - 88.0, orb_c.y - 76.0),
            pos2(inner.right() + 4.0, inner.bottom() + 4.0),
        );
        let can_toggle = matches!(conn, Conn::Disconnected | Conn::Connected | Conn::Connecting);
        let enabled = can_toggle && (conn != Conn::Disconnected || self.admin);
        let orb_resp = ui.interact(
            hit,
            ui.scope_id().with("hero_orb"),
            if enabled { egui::Sense::click() } else { egui::Sense::hover() },
        );
        let hover_t = ui.ctx().animate_bool_with_time(
            orb_resp.id.with("hov"),
            orb_resp.hovered() && enabled,
            0.12,
        );
        let pressed = orb_resp.is_pointer_button_down_on() && enabled;
        draw_orb(ui.painter(), orb_c, conn, t, enabled, hover_t, pressed);
        let (caption, caption_col) = match conn {
            Conn::Disconnected => ("Подключиться", theme::TEXT_2),
            Conn::Connecting => ("Отменить", theme::TEXT_2),
            Conn::Connected => ("Отключиться", theme::TEXT_2),
            Conn::Disconnecting => ("Отключаюсь…", theme::MUTED),
        };
        let cap_col = if enabled {
            theme::mix(caption_col, theme::TEXT, hover_t)
        } else {
            theme::MUTED
        };
        ui.painter().text(
            pos2(orb_c.x, caption_y),
            Align2::CENTER_CENTER,
            caption,
            theme::f_med(13.5),
            cap_col,
        );
        if orb_resp.hovered() && enabled {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Текст слева
        let p = ui.painter();
        let (title, title_col, dot_col) = match conn {
            Conn::Disconnected => ("Отключено", theme::TEXT, theme::MUTED),
            Conn::Connecting => ("Подключение…", theme::VPN, theme::VPN),
            Conn::Connected => ("Подключено", theme::ACCENT, theme::ACCENT),
            Conn::Disconnecting => ("Отключение…", theme::VPN, theme::VPN),
        };
        p.circle_filled(pos2(left + 5.0, top + 22.0), 4.5, dot_col);
        p.text(
            pos2(left + 22.0, top + 22.0),
            Align2::LEFT_CENTER,
            title,
            theme::f_semi(30.0),
            title_col,
        );

        let endpoint = self
            .profile
            .as_ref()
            .map(|p| format!("Сервер {}", p.endpoint))
            .unwrap_or_default();

        match conn {
            Conn::Connected => {
                let up = self.uptime().map(fmt_duration).unwrap_or_default();
                p.text(
                    pos2(left, top + 78.0),
                    Align2::LEFT_CENTER,
                    up,
                    theme::f_med(44.0),
                    theme::TEXT,
                );
                p.text(
                    pos2(left, top + 122.0),
                    Align2::LEFT_CENTER,
                    endpoint,
                    theme::f_reg(13.5),
                    theme::TEXT_2,
                );
                // статистика внизу слева
                use std::sync::atomic::Ordering::Relaxed;
                let rx = fmt_bytes(self.engine.stats.rx_bytes.load(Relaxed));
                let tx = fmt_bytes(self.engine.stats.tx_bytes.load(Relaxed));
                let sy = inner.bottom() - 8.0;
                let x = left;
                let w1 = draw_stat(p, x, sy, Icon::ArrowDown, "Принято", &rx);
                let _ = draw_stat(p, x + w1 + 28.0, sy, Icon::ArrowUp, "Отправлено", &tx);
            }
            Conn::Disconnected => {
                p.text(
                    pos2(left, top + 70.0),
                    Align2::LEFT_CENTER,
                    endpoint,
                    theme::f_reg(14.0),
                    theme::TEXT_2,
                );
            }
            Conn::Connecting => {
                let slow = self
                    .connecting_for()
                    .map(|d| d > Duration::from_secs(15))
                    .unwrap_or(false);
                let (sub, col) = if slow {
                    ("Подключение идёт долго — подробности в журнале", theme::WARN)
                } else {
                    ("Ожидаю ответа сервера", theme::TEXT_2)
                };
                p.text(
                    pos2(left, top + 70.0),
                    Align2::LEFT_CENTER,
                    sub,
                    theme::f_reg(14.0),
                    col,
                );
            }
            Conn::Disconnecting => {
                p.text(
                    pos2(left, top + 70.0),
                    Align2::LEFT_CENTER,
                    "Закрываю туннель",
                    theme::f_reg(14.0),
                    theme::TEXT_2,
                );
            }
        }

        if orb_resp.clicked() && enabled {
            match conn {
                Conn::Disconnected => self.connect(),
                Conn::Connecting | Conn::Connected => self.disconnect(),
                Conn::Disconnecting => {}
            }
        }
    }

    fn mid_cards(&mut self, ui: &mut Ui, w: f32) {
        let h = 172.0;
        let gap = 16.0;
        let left_w = ((w - gap) * 0.57).floor();
        let right_w = w - gap - left_w;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 0.0);
            self.routing_card(ui, left_w, h);
            self.profile_card(ui, right_w, h);
        });
    }

    fn routing_card(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let mut open_sites = false;
        let rest = self.settings.mode.unwrap_or(SplitMode::AllExcept);
        let (n_vpn, n_direct) = self.rules.counts();
        let plan_routes = self.plan.as_ref().map(|p| p.route_count());
        theme::card_sized(ui, w, h, 20.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            ui.horizontal(|ui| {
                ui.label(theme::t_semi("Маршрутизация", 15.0, theme::TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button_sm(ui, "Настроить", Some(Icon::ArrowRight), BtnKind::Ghost, true)
                        .clicked()
                    {
                        open_sites = true;
                    }
                });
            });
            ui.add_space(10.0);
            let (headline, sub) = match rest {
                SplitMode::AllExcept => ("Всё через туннель", "Исключения — в списке «Напрямую»"),
                SplitMode::OnlyListed => ("Только выбранные сайты", "Остальное идёт напрямую"),
            };
            ui.label(theme::t_med(headline, 18.0, theme::TEXT));
            ui.add_space(3.0);
            ui.label(theme::t_reg(sub, 13.0, theme::TEXT_2));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 20.0;
                stat_inline(ui, theme::VPN, "Через туннель", n_vpn);
                stat_inline(ui, theme::DIRECT, "Напрямую", n_direct);
                if let Some(n) = plan_routes {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(theme::t_reg(format!("{n} в плане"), 12.5, theme::MUTED));
                    });
                }
            });
        });
        if open_sites {
            self.page = Page::Sites;
            self.sheet = Sheet::None;
        }
    }

    fn profile_card(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let mut open_settings = false;
        let profile = self.profile.clone();
        theme::card_sized(ui, w, h, 20.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            ui.horizontal(|ui| {
                ui.label(theme::t_semi("Профиль WireGuard", 15.0, theme::TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button_sm(ui, "Заменить", None, BtnKind::Ghost, true).clicked() {
                        open_settings = true;
                    }
                });
            });
            ui.add_space(12.0);
            if let Some(p) = &profile {
                kv_row(ui, "Сервер", &p.endpoint);
                ui.add_space(8.0);
                kv_row(ui, "Адрес в туннеле", &p.address);
            } else {
                ui.label(theme::t_reg("Профиль не загружен", 13.5, theme::TEXT_2));
            }
        });
        if open_settings {
            self.open_sheet(Sheet::Settings);
        }
    }

    fn events_card(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let mut copy = false;
        let mut open_log = false;
        let all = self.engine.lines();
        let tail: Vec<_> = all.iter().rev().take(4).rev().cloned().collect();
        theme::card_sized(ui, w, h.max(96.0), 18.0, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            ui.horizontal(|ui| {
                ui.label(theme::t_semi("Последние события", 15.0, theme::TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button_sm(ui, "Весь журнал", Some(Icon::ArrowRight), BtnKind::Ghost, true)
                        .clicked()
                    {
                        open_log = true;
                    }
                    if theme::button_sm(ui, "Копировать", Some(Icon::Copy), BtnKind::Ghost, true)
                        .clicked()
                    {
                        copy = true;
                    }
                });
            });
            ui.add_space(8.0);
            if tail.is_empty() {
                ui.label(theme::t_reg("Событий пока нет", 13.0, theme::TEXT_2));
            } else {
                for l in &tail {
                    let col = match l.level {
                        Level::Info => theme::TEXT_2,
                        Level::Warn => theme::WARN,
                        Level::Error => theme::ERROR,
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(theme::t_mono(&l.time, 12.0, theme::MUTED));
                        ui.add(
                            Label::new(theme::t_mono(single_line(&l.text, 120), 12.0, col))
                                .truncate(),
                        );
                    });
                    ui.add_space(5.0);
                }
            }
        });
        if copy {
            let ctx = ui.ctx().clone();
            self.copy_log(&ctx);
        }
        if open_log {
            self.open_sheet(Sheet::Log);
        }
    }

    pub(super) fn copy_log(&mut self, ctx: &egui::Context) {
        let text: String = self
            .engine
            .lines()
            .iter()
            .map(|l| format!("{} {}\n", l.time, l.text))
            .collect();
        ctx.copy_text(text);
        self.toast("Журнал скопирован");
    }

    // ───────────── онбординг: профиля ещё нет ─────────────

    fn onboarding(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let col_w = 620.0f32.min(width);
        let side = ((width - col_w) * 0.5).max(0.0);
        ScrollArea::vertical()
            .id_salt("onboard_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !self.admin {
                    let mut restart = false;
                    let ctx = ui.ctx().clone();
                    theme::alert(ui, width, theme::WARN, Icon::WarningCircle, |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(theme::t_med("Нужны права администратора", 14.0, theme::TEXT));
                            ui.add(
                                Label::new(theme::t_reg(
                                    "Без них TunnelSplit не сможет создать сетевой адаптер и изменить маршруты Windows.",
                                    13.0,
                                    theme::TEXT_2,
                                ))
                                .wrap(),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            if theme::button_sm(
                                ui,
                                "Перезапустить",
                                Some(Icon::ArrowClockwise),
                                BtnKind::Secondary,
                                true,
                            )
                            .clicked()
                            {
                                restart = true;
                            }
                        });
                    });
                    if restart {
                        self.restart_elevated(&ctx);
                    }
                    ui.add_space(14.0);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        theme::card(32.0).show(ui, |ui| {
                            ui.set_width(col_w - 64.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.vertical_centered(|ui| {
                                let (ir, _) = ui.allocate_exact_size(vec2(340.0, 104.0), egui::Sense::hover());
                                paint_split_mark(ui.painter(), ir);
                                ui.add_space(18.0);
                                ui.label(theme::t_semi("Добавьте профиль WireGuard", 24.0, theme::TEXT));
                                ui.add_space(9.0);
                                ui.add(
                                    Label::new(theme::t_reg(
                                        "Нужен файл .conf, который вы уже используете в обычном клиенте. Ключи остаются на этом компьютере.",
                                        14.0,
                                        theme::TEXT_2,
                                    ))
                                    .wrap(),
                                );
                            });
                            ui.add_space(22.0);

                            // Зона перетаскивания (кликабельная)
                            let dsize = vec2(ui.available_width(), 94.0);
                            let (drect, dresp) = ui.allocate_exact_size(dsize, egui::Sense::click());
                            let dt = ui
                                .ctx()
                                .animate_bool_with_time(dresp.id.with("hov"), dresp.hovered(), 0.12);
                            let dp = ui.painter();
                            dp.rect(
                                drect,
                                CornerRadius::same(14),
                                theme::mix(theme::SURFACE, theme::SURFACE_2, 0.55),
                                Stroke::new(
                                    1.0,
                                    theme::mix(theme::BORDER_STRONG, theme::ACCENT, 0.65 * dt),
                                ),
                                egui::epaint::StrokeKind::Inside,
                            );
                            let dc = drect.center();
                            theme::paint_icon_centered(
                                dp,
                                Icon::Upload,
                                pos2(dc.x, drect.top() + 27.0),
                                24.0,
                                theme::mix(theme::MUTED, theme::ACCENT, dt),
                            );
                            dp.text(
                                pos2(dc.x, drect.top() + 54.0),
                                Align2::CENTER_CENTER,
                                "Перетащите файл .conf в окно",
                                theme::f_med(14.0),
                                theme::TEXT,
                            );
                            dp.text(
                                pos2(dc.x, drect.top() + 74.0),
                                Align2::CENTER_CENTER,
                                if cfg!(windows) {
                                    "или выберите его на компьютере"
                                } else {
                                    "или укажите путь ниже"
                                },
                                theme::f_reg(12.5),
                                theme::TEXT_2,
                            );
                            if dresp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if dresp.clicked() && cfg!(windows) && self.pick_rx.is_none() {
                                let ctx = ui.ctx().clone();
                                self.pick_conf(&ctx);
                            }

                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                if cfg!(windows) {
                                    if theme::button(
                                        ui,
                                        "Выбрать файл…",
                                        Some(Icon::FolderOpen),
                                        BtnKind::Secondary,
                                        self.pick_rx.is_none(),
                                    )
                                    .clicked()
                                    {
                                        let ctx = ui.ctx().clone();
                                        self.pick_conf(&ctx);
                                    }
                                }
                                if theme::button_sm(
                                    ui,
                                    if self.onboarding_path_open {
                                        "Скрыть ручной ввод"
                                    } else {
                                        "Указать путь вручную"
                                    },
                                    None,
                                    BtnKind::Ghost,
                                    true,
                                )
                                .clicked()
                                {
                                    self.onboarding_path_open = !self.onboarding_path_open;
                                }
                            });

                            if self.onboarding_path_open || self.import_err.is_some() {
                                ui.add_space(10.0);
                                let total = ui.available_width();
                                ui.horizontal(|ui| {
                                    let field_w = (total - 96.0).max(120.0);
                                    let out = theme::text_input(
                                        ui,
                                        "onboard_path",
                                        &mut self.conf_path,
                                        r"C:\Users\…\profile.conf",
                                        field_w,
                                        38.0,
                                        self.import_err.is_some(),
                                        None,
                                        false,
                                    );
                                    if out.submitted {
                                        self.import_from_input();
                                    }
                                    let mut load = false;
                                    if theme::button_sized(ui, "Загрузить", None, BtnKind::Primary, true, 38.0)
                                        .clicked()
                                    {
                                        load = true;
                                    }
                                    if load {
                                        self.import_from_input();
                                    }
                                });
                                if let Some(e) = self.import_err.clone() {
                                    ui.add_space(6.0);
                                    ui.label(theme::t_reg(e, 12.5, theme::ERROR));
                                }
                            }

                            if !self.conf_candidates.is_empty() {
                                ui.add_space(18.0);
                                ui.label(theme::t_reg("Найдено на компьютере", 12.5, theme::MUTED));
                                ui.add_space(6.0);
                                let found: Vec<PathBuf> = self.conf_candidates.clone();
                                for p in found {
                                    let name = p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    let folder = p
                                        .parent()
                                        .map(|d| d.display().to_string())
                                        .unwrap_or_default();
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 42.0),
                                        egui::Sense::click(),
                                    );
                                    let hov = ui
                                        .ctx()
                                        .animate_bool_with_time(resp.id.with("hov"), resp.hovered(), 0.1);
                                    if hov > 0.0 {
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(10),
                                            theme::alpha(theme::white(255), (16.0 * hov) as u8),
                                        );
                                    }
                                    let pnt = ui.painter();
                                    theme::paint_icon_centered(
                                        pnt,
                                        Icon::FileText,
                                        pos2(rect.left() + 20.0, rect.center().y),
                                        20.0,
                                        theme::TEXT_2,
                                    );
                                    pnt.text(
                                        pos2(rect.left() + 40.0, rect.center().y - 8.0),
                                        Align2::LEFT_CENTER,
                                        truncate_chars(&name, 48),
                                        theme::f_med(13.5),
                                        theme::TEXT,
                                    );
                                    pnt.text(
                                        pos2(rect.left() + 40.0, rect.center().y + 9.0),
                                        Align2::LEFT_CENTER,
                                        truncate_chars(&folder, 60),
                                        theme::f_reg(11.5),
                                        theme::MUTED,
                                    );
                                    theme::paint_icon_centered(
                                        pnt,
                                        Icon::ArrowRight,
                                        pos2(rect.right() - 18.0, rect.center().y),
                                        16.0,
                                        theme::mix(theme::MUTED, theme::TEXT, hov),
                                    );
                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if resp.clicked() {
                                        self.import_profile(&p);
                                    }
                                }
                            }
                        });

                        ui.add_space(14.0);
                        ui.vertical_centered(|ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                // центрируем строку вручную
                                let text = "Профиль сохраняется локально в папке данных TunnelSplit";
                                let galley = ui.painter().layout_no_wrap(
                                    text.to_owned(),
                                    theme::f_reg(12.0),
                                    Color32::PLACEHOLDER,
                                );
                                let total = 14.0 + 6.0 + galley.size().x;
                                ui.add_space(((ui.available_width() - total) * 0.5).max(0.0));
                                theme::icon(ui, Icon::Lock, 14.0, theme::MUTED);
                                ui.painter().galley(
                                    pos2(ui.cursor().min.x, ui.cursor().min.y + 2.0),
                                    galley,
                                    theme::MUTED,
                                );
                            });
                        });
                    });
                });
            });
    }
}

/// Рисует кругляш питания в одном из состояний.
fn draw_orb(
    p: &egui::Painter,
    c: egui::Pos2,
    conn: Conn,
    t: f32,
    enabled: bool,
    hover_t: f32,
    pressed: bool,
) {
    let r = 62.0;
    match conn {
        Conn::Disconnected => {
            if enabled && hover_t > 0.0 {
                p.circle_stroke(
                    c,
                    r + 6.0,
                    Stroke::new(1.5, theme::alpha(theme::ACCENT, (80.0 * hover_t) as u8)),
                );
            }
            let fill = if !enabled {
                theme::SURFACE_2
            } else if pressed {
                theme::ACCENT_PRESS
            } else {
                theme::mix(theme::ACCENT, theme::ACCENT_HOVER, hover_t)
            };
            p.circle_filled(c, r, fill);
            theme::paint_icon_centered(
                p,
                Icon::Power,
                c,
                50.0,
                if enabled { theme::ON_ACCENT } else { theme::MUTED },
            );
        }
        Conn::Connected => {
            let pulse = 0.5 + 0.5 * (t * 1.5).sin();
            p.circle_stroke(
                c,
                r + 8.0 + 3.0 * pulse,
                Stroke::new(1.5, theme::alpha(theme::ACCENT, (26.0 + 26.0 * pulse) as u8)),
            );
            let base = if pressed {
                Color32::from_rgb(0x0D, 0x27, 0x1E)
            } else {
                theme::mix(
                    Color32::from_rgb(0x11, 0x25, 0x1E),
                    Color32::from_rgb(0x17, 0x33, 0x28),
                    hover_t,
                )
            };
            p.circle_filled(c, r, base);
            p.circle_stroke(c, r, Stroke::new(1.8, theme::ACCENT));
            theme::paint_icon_centered(p, Icon::Power, c, 50.0, theme::ACCENT);
        }
        Conn::Connecting | Conn::Disconnecting => {
            let dim = conn == Conn::Disconnecting;
            let col = if dim { theme::alpha(theme::VPN, 130) } else { theme::VPN };
            p.circle_filled(c, r, theme::SURFACE_2);
            p.circle_stroke(c, r, Stroke::new(1.0, theme::white(26)));
            let start = t * theme::SPIN_SPEED;
            let sweep = 1.9 + 0.35 * (t * 2.1).sin();
            theme::arc(p, c, r + 7.0, start, sweep, 3.0, col);
            theme::paint_icon_centered(p, Icon::Power, c, 50.0, col);
        }
    }
}

/// Строка статистики трафика: иконка, подпись, значение. Возвращает ширину.
fn draw_stat(
    p: &egui::Painter,
    x: f32,
    y: f32,
    icon: Icon,
    label: &str,
    value: &str,
) -> f32 {
    theme::paint_icon_centered(p, icon, pos2(x + 8.0, y), 15.0, theme::MUTED);
    let lg = p.layout_no_wrap(label.to_owned(), theme::f_reg(13.0), theme::MUTED);
    let lx = x + 20.0;
    let lw = lg.size().x;
    p.galley(pos2(lx, y - lg.size().y / 2.0), lg, theme::MUTED);
    let vg = p.layout_no_wrap(value.to_owned(), theme::f_med(14.0), theme::TEXT);
    let vx = lx + lw + 7.0;
    let vw = vg.size().x;
    p.galley(pos2(vx, y - vg.size().y / 2.0), vg, theme::TEXT);
    vx + vw - x
}
// ═══════════════════════ ЭКРАН «САЙТЫ» ═══════════════════════

impl App {
    pub(super) fn page_sites(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        ui.spacing_mut().item_spacing.y = 0.0;
        self.mode_card(ui, w);
        ui.add_space(16.0);
        let h = ui.available_height().max(240.0);
        let gap = 16.0;
        let col_w = ((w - gap) * 0.5).floor();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 0.0);
            self.site_list(ui, Route::Vpn, col_w, h);
            self.site_list(ui, Route::Direct, col_w, h);
        });
    }

    fn mode_card(&mut self, ui: &mut Ui, w: f32) {
        let mut changed_mode: Option<SplitMode> = None;
        let current = self.settings.mode.unwrap_or(SplitMode::AllExcept);
        theme::card_sized(ui, w, 92.0, 20.0, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(theme::t_semi("Весь остальной трафик", 15.0, theme::TEXT));
                    ui.add_space(4.0);
                    let desc = match current {
                        SplitMode::AllExcept => "Всё, что не попало в списки, идёт через туннель",
                        SplitMode::OnlyListed => "Всё, что не попало в списки, идёт напрямую",
                    };
                    ui.label(theme::t_reg(desc, 13.0, theme::TEXT_2));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut mode = current;
                    if theme::segmented(
                        ui,
                        304.0,
                        36.0,
                        &mut mode,
                        &[
                            (SplitMode::AllExcept, "Через туннель", theme::VPN),
                            (SplitMode::OnlyListed, "Напрямую", theme::DIRECT),
                        ],
                    ) {
                        changed_mode = Some(mode);
                    }
                });
            });
        });
        if let Some(m) = changed_mode {
            self.settings.mode = Some(m);
            self.save_settings();
        }
    }

    fn site_list(&mut self, ui: &mut Ui, route: Route, w: f32, h: f32) {
        let (title, color) = match route {
            Route::Vpn => ("Через туннель", theme::VPN),
            Route::Direct => ("Напрямую", theme::DIRECT),
        };
        let rows: Vec<(String, String, Color32)> = self
            .rules
            .with_route(route)
            .map(|r| {
                let (info, c) = self.site_info(&r.pattern, route);
                (r.pattern.clone(), info, c)
            })
            .collect();
        let mode = self.settings.mode.unwrap_or(SplitMode::AllExcept);
        let redundant_note: Option<&'static str> = match route {
            Route::Vpn if mode == SplitMode::AllExcept => Some(
                "Сейчас всё и так идёт через туннель. Список понадобится, если выбрать «Напрямую» для остального трафика.",
            ),
            Route::Direct if mode == SplitMode::OnlyListed => Some(
                "Сейчас всё и так идёт напрямую. Список понадобится, если выбрать «Через туннель» для остального трафика.",
            ),
            _ => None,
        };
        let input_id = match route {
            Route::Vpn => "vpn_input",
            Route::Direct => "direct_input",
        };
        let pad = 16.0;
        let indent = 10.0;
        let inner_w = w - pad * 2.0 - indent * 2.0;

        let mut submit = false;
        let mut remove: Option<String> = None;
        let err_present = match route {
            Route::Vpn => self.vpn_err.is_some(),
            Route::Direct => self.direct_err.is_some(),
        };

        theme::card_sized(ui, w, h, pad, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

            // Заголовок списка
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 20.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 3.6, color);
                ui.label(theme::t_semi(title, 15.0, theme::TEXT));
                theme::badge(ui, &rows.len().to_string());
                if let Some(note) = redundant_note {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        let (ir, iresp) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::hover());
                        theme::paint_icon_centered(ui.painter(), Icon::Info, ir.center(), 17.0, theme::MUTED);
                        iresp.on_hover_ui(|ui| {
                            ui.set_max_width(260.0);
                            ui.label(theme::t_reg(note, 12.5, theme::TEXT));
                        });
                    });
                }
            });
            ui.add_space(10.0);

            // Поле добавления
            ui.horizontal(|ui| {
                ui.add_space(indent);
                let input = match route {
                    Route::Vpn => &mut self.vpn_input,
                    Route::Direct => &mut self.direct_input,
                };
                let out = theme::text_input(
                    ui,
                    input_id,
                    input,
                    "example.com или 10.0.0.0/8",
                    inner_w,
                    38.0,
                    err_present,
                    Some(Icon::Plus),
                    true,
                );
                if out.submitted {
                    submit = true;
                    out.resp.request_focus();
                }
                if out.action {
                    submit = true;
                }
                // Пользователь начал править запись — старая ошибка больше не актуальна.
                if out.resp.changed() {
                    match route {
                        Route::Vpn => self.vpn_err = None,
                        Route::Direct => self.direct_err = None,
                    }
                }
            });

            let err_text = match route {
                Route::Vpn => self.vpn_err.clone(),
                Route::Direct => self.direct_err.clone(),
            };
            if let Some(e) = err_text {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.label(theme::t_reg(e, 12.5, theme::ERROR));
                });
                ui.add_space(4.0);
            }
            ui.add_space(8.0);

            // Список правил (занимает оставшуюся высоту карточки)
            let list_w = w - pad * 2.0 - indent * 2.0;
            let list_h = ui.available_height().max(60.0);
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.vertical(|ui| {
                    ui.set_width(list_w);
                    ui.set_height(list_h);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ScrollArea::vertical()
                        .id_salt(("rules", route.as_str()))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(list_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if rows.is_empty() {
                                ui.add_space(26.0);
                                ui.vertical_centered(|ui| {
                                    theme::icon(ui, Icon::Signpost, 24.0, theme::MUTED);
                                    ui.add_space(6.0);
                                    ui.label(theme::t_med("Пока пусто", 14.0, theme::TEXT_2));
                                    ui.add_space(2.0);
                                    ui.label(theme::t_reg(
                                        "Добавьте домен, IP-адрес или подсеть",
                                        12.5,
                                        theme::MUTED,
                                    ));
                                });
                            }
                            for (i, (pattern, info, icolor)) in rows.iter().enumerate() {
                                let (rect, rresp) = ui.allocate_exact_size(
                                    vec2(list_w, 40.0),
                                    egui::Sense::hover(),
                                );
                                let hovered = rresp.hovered();
                                let p = ui.painter();
                                if hovered {
                                    p.rect_filled(rect, CornerRadius::same(8), theme::white(14));
                                } else if i + 1 < rows.len() {
                                    p.hline(
                                        rect.x_range(),
                                        rect.bottom() + 1.0,
                                        Stroke::new(1.0, theme::alpha(theme::BORDER, 150)),
                                    );
                                }
                                p.text(
                                    pos2(rect.left() + 10.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    truncate_chars(pattern, 34),
                                    theme::f_med(14.0),
                                    theme::TEXT,
                                );
                                let dr = Rect::from_center_size(
                                    pos2(rect.right() - 10.0 - 14.0, rect.center().y),
                                    vec2(28.0, 28.0),
                                );
                                let dresp = ui.interact(
                                    dr,
                                    ui.make_persistent_id(("del", route.as_str(), pattern.as_str())),
                                    egui::Sense::click(),
                                );
                                // подсказка-рамка при наведении на строку
                                let d_hover = dresp.hovered();
                                if d_hover {
                                    p.rect_filled(dr, CornerRadius::same(8), theme::alpha(theme::ERROR, 34));
                                }
                                theme::paint_icon_centered(
                                    p,
                                    Icon::X,
                                    dr.center(),
                                    15.0,
                                    if d_hover {
                                        theme::ERROR
                                    } else if hovered {
                                        theme::TEXT_2
                                    } else {
                                        theme::MUTED
                                    },
                                );
                                p.text(
                                    pos2(dr.left() - 6.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    info,
                                    theme::f_reg(12.5),
                                    *icolor,
                                );
                                if d_hover {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if dresp.clicked() {
                                    remove = Some(pattern.clone());
                                }
                            }
                        });
                });
            });
        });

        if submit {
            self.add_site(route);
        }
        if let Some(p) = remove {
            self.remove_site(&p);
        }
    }

    /// Подпись справа в строке: сколько IP нашли у домена и т.п.
    fn site_info(&self, pattern: &str, route: Route) -> (String, Color32) {
        match parse_pattern(pattern) {
            Ok(Pattern::Cidr(net)) => {
                if net.prefix_len() == 32 {
                    ("IPv4-адрес".into(), theme::MUTED)
                } else {
                    ("IPv4-сеть".into(), theme::MUTED)
                }
            }
            Ok(Pattern::CidrV6(net)) => {
                if net.prefix_len() == 128 {
                    ("IPv6-адрес".into(), theme::MUTED)
                } else {
                    ("IPv6-сеть".into(), theme::MUTED)
                }
            }
            Ok(Pattern::Domain(d)) => match &self.plan {
                Some(plan) => match plan
                    .resolved
                    .iter()
                    .find(|r| r.route == route && r.pattern.eq_ignore_ascii_case(&d))
                {
                    Some(r) if r.error.is_some() => ("IP не найден".into(), theme::ERROR),
                    Some(r) => {
                        let v6 = r.ips.iter().filter(|ip| ip.is_ipv6()).count();
                        let text = if v6 > 0 {
                            format!("{} IP · IPv6: {v6}", r.ips.len())
                        } else {
                            format!("{} IP", r.ips.len())
                        };
                        (text, theme::TEXT_2)
                    }
                    None => ("определяю…".into(), theme::MUTED),
                },
                None => ("определяю…".into(), theme::MUTED),
            },
            Err(_) => ("ошибка в записи".into(), theme::ERROR),
        }
    }

    fn add_site(&mut self, route: Route) {
        let raw = match route {
            Route::Vpn => self.vpn_input.trim().to_string(),
            Route::Direct => self.direct_input.trim().to_string(),
        };
        if raw.is_empty() {
            return;
        }
        // Если такая запись уже есть в другом списке — она переедет, скажем об этом.
        let moved_from = parse_pattern(&raw).ok().and_then(|p| {
            let canon = p.canonical();
            self.rules
                .rule
                .iter()
                .find(|r| r.pattern.eq_ignore_ascii_case(&canon) && r.route != route)
                .map(|_| canon)
        });
        let already = parse_pattern(&raw).ok().map(|p| p.canonical()).map(|canon| {
            self.rules
                .rule
                .iter()
                .any(|r| r.pattern.eq_ignore_ascii_case(&canon) && r.route == route)
        });
        let err_slot = match route {
            Route::Vpn => &mut self.vpn_err,
            Route::Direct => &mut self.direct_err,
        };
        if already == Some(true) {
            *err_slot = Some("Этот адрес уже есть в списке".into());
            return;
        }
        match self.rules.add(route, &raw, None) {
            Ok(_) => {
                match route {
                    Route::Vpn => {
                        self.vpn_input.clear();
                        self.vpn_err = None;
                    }
                    Route::Direct => {
                        self.direct_input.clear();
                        self.direct_err = None;
                    }
                }
                if let Some(canon) = moved_from {
                    let to = match route {
                        Route::Vpn => "«Через туннель»",
                        Route::Direct => "«Напрямую»",
                    };
                    self.toast(format!("{canon} перенесён в список {to}"));
                }
                self.save_rules();
            }
            Err(_) => {
                *err_slot = Some("Не похоже на сайт или IP-адрес. Пример: example.com".into());
            }
        }
    }

    fn remove_site(&mut self, pattern: &str) {
        if self.rules.remove(pattern).is_ok() {
            self.save_rules();
        }
    }
}
// ═══════════════════════ ВЫДВИЖНЫЕ ПАНЕЛИ ═══════════════════════

/// Строка с тумблером: подпись (и необязательное описание) слева, переключатель справа.
fn switch_row(ui: &mut Ui, title: &str, desc: Option<&str>, value: &mut bool) -> bool {
    let mut changed = false;
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let before = *value;
        theme::switch(ui, value);
        if *value != before {
            changed = true;
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(theme::t_med(title, 14.0, theme::TEXT));
            if let Some(d) = desc {
                ui.add(Label::new(theme::t_reg(d, 12.5, theme::TEXT_2)).wrap());
            }
        });
    });
    changed
}

impl App {
    /// Содержимое панели «Настройки». Возвращает true, если панель нужно закрыть.
    pub(super) fn settings_content(&mut self, ui: &mut Ui, w: f32, h: f32) -> bool {
        let mut close = false;
        let full = Rect::from_min_size(ui.max_rect().min, vec2(w, h));

        // Шапка
        let hdr = Rect::from_min_size(full.min, vec2(w, 60.0));
        ui.painter().text(
            pos2(hdr.left() + 24.0, hdr.center().y),
            Align2::LEFT_CENTER,
            "Настройки",
            theme::f_semi(17.0),
            theme::TEXT,
        );
        let close_rect = Rect::from_center_size(
            pos2(hdr.right() - 24.0 - 17.0, hdr.center().y),
            vec2(34.0, 34.0),
        );
        let mut cr = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(close_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if theme::icon_button(
            &mut cr,
            Icon::X,
            vec2(34.0, 34.0),
            18.0,
            theme::TEXT_2,
            theme::TEXT,
            theme::white(24),
            true,
        )
        .clicked()
        {
            close = true;
        }
        ui.painter().hline(
            hdr.x_range(),
            hdr.bottom(),
            Stroke::new(1.0, theme::alpha(theme::BORDER, 170)),
        );

        // Тело
        let footer_h = 46.0;
        let body = Rect::from_min_max(
            pos2(full.left() + 24.0, hdr.bottom() + 18.0),
            pos2(full.right() - 24.0, full.bottom() - footer_h),
        );
        let body_w = body.width();
        let mut b = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Min)),
        );

        let mut changed = false;
        let mut autostart_change: Option<bool> = None;
        // Если открыт список профилей, Esc закрывает сначала его, а не всю панель.
        let menu_was_open = self.profile_menu_open;

        ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(&mut b, |ui| {
                ui.set_width(body_w);
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);

                // Заголовок секции и название выбранного конфига напротив него.
                ui.horizontal(|ui| {
                    ui.label(theme::t_med("Профиль WireGuard", 13.0, theme::TEXT_2));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        match self.profile_name.clone() {
                            Some(n) => {
                                ui.add(Label::new(theme::t_med(n, 13.0, theme::TEXT)).truncate())
                            }
                            None => ui.add(
                                Label::new(theme::t_reg("не выбран", 13.0, theme::MUTED))
                                    .truncate(),
                            ),
                        };
                    });
                });
                ui.add_space(10.0);
                if let Some(p) = self.profile.clone() {
                    kv_row(ui, "Сервер", &p.endpoint);
                    ui.add_space(8.0);
                    kv_row(ui, "Адрес в туннеле", &p.address);
                } else {
                    ui.label(theme::t_reg("Профиль не загружен", 13.5, theme::TEXT));
                }
                ui.add_space(14.0);
                if cfg!(windows) {
                    let waiting = self.pick_rx.is_some();
                    if theme::button(
                        ui,
                        "Выбрать файл…",
                        Some(Icon::FolderOpen),
                        BtnKind::Secondary,
                        !waiting,
                    )
                    .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        self.pick_conf(&ctx);
                    }
                    ui.add_space(8.0);
                }
                // Выпадающий список сохранённых конфигов (вместо поля с путём).
                let names = self.profiles.names();
                let active_idx = self
                    .profile_name
                    .as_deref()
                    .and_then(|n| self.profiles.position(n));
                let mut open = self.profile_menu_open;
                let placeholder = if names.is_empty() {
                    "Загруженных профилей пока нет"
                } else {
                    "Выберите профиль"
                };
                let chosen = theme::dropdown(
                    ui,
                    "sheet_profile",
                    body_w,
                    38.0,
                    &names,
                    active_idx,
                    placeholder,
                    &mut open,
                );
                self.profile_menu_open = open;
                if let Some(i) = chosen {
                    self.activate_profile(i);
                }
                if let Some(e) = self.import_err.clone() {
                    ui.add_space(6.0);
                    ui.label(theme::t_reg(e, 12.5, theme::ERROR));
                }
                if !self.conf_candidates.is_empty() {
                    ui.add_space(10.0);
                    let found: Vec<PathBuf> = self.conf_candidates.clone();
                    for p in found {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let (rect, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 32.0),
                            egui::Sense::click(),
                        );
                        let ht = ui
                            .ctx()
                            .animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
                        if ht > 0.0 {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(8),
                                theme::white((16.0 * ht) as u8),
                            );
                        }
                        let pp = ui.painter();
                        theme::paint_icon_centered(
                            pp,
                            Icon::FileText,
                            pos2(rect.left() + 13.0, rect.center().y),
                            16.0,
                            theme::TEXT_2,
                        );
                        pp.text(
                            pos2(rect.left() + 28.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            truncate_chars(&name, 44),
                            theme::f_med(13.0),
                            theme::TEXT,
                        );
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            self.import_profile(&p);
                        }
                    }
                }

                ui.add_space(22.0);
                ui.label(theme::t_med("Дополнительно", 13.0, theme::TEXT_2));
                ui.add_space(12.0);

                let mut auto = self.settings.auto_connect;
                if switch_row(ui, "Подключаться при запуске", None, &mut auto) {
                    self.settings.auto_connect = auto;
                    changed = true;
                }
                ui.add_space(16.0);

                if cfg!(windows) {
                    let mut astart = self.settings.autostart;
                    if switch_row(ui, "Запускать при входе в Windows", None, &mut astart) {
                        autostart_change = Some(astart);
                    }
                    ui.add_space(16.0);
                }

                let mut restore = self.settings.restore_wireguard;
                if switch_row(
                    ui,
                    "Возвращать официальный WireGuard",
                    Some("Служба WireGuard с тем же адресом приостанавливается на время работы TunnelSplit."),
                    &mut restore,
                ) {
                    self.settings.restore_wireguard = restore;
                    changed = true;
                }

                ui.add_space(22.0);
                let (tog_rect, tog_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 26.0), egui::Sense::click());
                let p = ui.painter();
                theme::paint_icon_centered(
                    p,
                    if self.settings_open_dns {
                        Icon::CaretDown
                    } else {
                        Icon::CaretRight
                    },
                    pos2(tog_rect.left() + 8.0, tog_rect.center().y),
                    15.0,
                    theme::TEXT_2,
                );
                p.text(
                    pos2(tog_rect.left() + 22.0, tog_rect.center().y),
                    Align2::LEFT_CENTER,
                    "Как определяются сайты",
                    theme::f_med(13.5),
                    theme::TEXT,
                );
                if tog_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if tog_resp.clicked() {
                    self.settings_open_dns = !self.settings_open_dns;
                }
                if self.settings_open_dns {
                    ui.add_space(8.0);
                    theme::plain_card(Color32::from_rgb(0x10, 0x13, 0x17), 12, 14.0).show(ui, |ui| {
                        ui.set_width(body_w - 28.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.add(
                            Label::new(theme::t_reg(
                                "Сайты определяются по DNS, включая поддомены www, api, cdn и другие. «Безопасный DNS» (DoH) в браузере может обходить системный DNS — для точной работы списков его лучше отключить.",
                                12.5,
                                theme::TEXT_2,
                            ))
                            .wrap(),
                        );
                        ui.add(
                            Label::new(theme::t_reg(
                                "Ресурсы на других доменах (например, картинки на отдельном домене) добавляйте в список отдельно.",
                                12.5,
                                theme::TEXT_2,
                            ))
                            .wrap(),
                        );
                    });
                }
                ui.add_space(12.0);
            });

        if changed {
            self.save_settings();
        }
        if let Some(v) = autostart_change {
            self.apply_autostart(v);
        }

        // Подвал
        let fr = Rect::from_min_max(
            pos2(full.left() + 24.0, full.bottom() - footer_h),
            pos2(full.right() - 24.0, full.bottom()),
        );
        ui.painter().hline(
            fr.x_range(),
            fr.top(),
            Stroke::new(1.0, theme::alpha(theme::BORDER, 150)),
        );
        ui.painter().text(
            pos2(fr.left(), fr.center().y),
            Align2::LEFT_CENTER,
            concat!("TunnelSplit ", env!("CARGO_PKG_VERSION")),
            theme::f_reg(12.0),
            theme::MUTED,
        );
        ui.painter().text(
            pos2(fr.right(), fr.center().y),
            Align2::RIGHT_CENTER,
            "MIT",
            theme::f_reg(12.0),
            theme::MUTED,
        );

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !menu_was_open {
            close = true;
        }
        close
    }

    /// Содержимое панели «Журнал». Возвращает (закрыть, очистить).
    pub(super) fn log_content(&mut self, ui: &mut Ui, w: f32, h: f32) -> (bool, bool) {
        let mut close = false;
        let mut clear = false;
        let mut copy = false;
        let lines = self.engine.lines();
        let full = Rect::from_min_size(ui.max_rect().min, vec2(w, h));

        // Шапка
        let hdr = Rect::from_min_size(full.min, vec2(w, 60.0));
        let mut hui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(hdr)
                .layout(Layout::left_to_right(Align::Center)),
        );
        hui.spacing_mut().item_spacing.x = 4.0;
        hui.add_space(20.0);
        hui.label(theme::t_semi("Журнал", 17.0, theme::TEXT));
        hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(14.0);
            if theme::icon_button(
                ui,
                Icon::X,
                vec2(34.0, 34.0),
                18.0,
                theme::TEXT_2,
                theme::TEXT,
                theme::white(24),
                true,
            )
            .clicked()
            {
                close = true;
            }
            if theme::button_sm(ui, "Очистить", None, BtnKind::Ghost, !lines.is_empty()).clicked() {
                clear = true;
            }
            if theme::button_sm(ui, "Копировать", Some(Icon::Copy), BtnKind::Ghost, !lines.is_empty())
                .clicked()
            {
                copy = true;
            }
            ui.add_space(4.0);
        });
        ui.painter().hline(
            hdr.x_range(),
            hdr.bottom(),
            Stroke::new(1.0, theme::alpha(theme::BORDER, 170)),
        );

        // Тело
        let footer_h = 42.0;
        let body = Rect::from_min_max(
            pos2(full.left() + 18.0, hdr.bottom() + 12.0),
            pos2(full.right() - 14.0, full.bottom() - footer_h),
        );
        let body_w = body.width();
        let mut b = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(Layout::top_down(Align::Min)),
        );
        if lines.is_empty() {
            b.vertical_centered(|ui| {
                ui.add_space((body.height() * 0.36).max(20.0));
                ui.label(theme::t_reg("Здесь появятся события подключения", 13.5, theme::TEXT_2));
            });
        } else {
            ScrollArea::vertical()
                .id_salt("log_scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(&mut b, |ui| {
                    ui.set_width(body_w);
                    ui.spacing_mut().item_spacing.y = 7.0;
                    for l in &lines {
                        let col = match l.level {
                            Level::Info => Color32::from_rgb(0xC4, 0xCB, 0xD2),
                            Level::Warn => theme::WARN,
                            Level::Error => theme::ERROR,
                        };
                        let mut job = LayoutJob::default();
                        job.wrap.max_width = body_w - 22.0;
                        job.append(
                            &format!("{}  ", l.time),
                            0.0,
                            TextFormat {
                                font_id: theme::f_mono(11.5),
                                color: theme::MUTED,
                                ..Default::default()
                            },
                        );
                        job.append(
                            &l.text,
                            0.0,
                            TextFormat {
                                font_id: theme::f_mono(12.5),
                                color: col,
                                ..Default::default()
                            },
                        );
                        ui.add(Label::new(job));
                    }
                });
        }

        // Подвал
        let fr = Rect::from_min_max(
            pos2(full.left() + 20.0, full.bottom() - footer_h),
            pos2(full.right() - 20.0, full.bottom()),
        );
        ui.painter().hline(
            fr.x_range(),
            fr.top(),
            Stroke::new(1.0, theme::alpha(theme::BORDER, 150)),
        );
        let mut fui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(fr.shrink2(vec2(4.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        fui.add(Label::new(theme::t_reg(
            format!("Файл: {}", self.engine.log_file().display()),
            12.0,
            theme::MUTED,
        )).truncate());

        if copy {
            let ctx = ui.ctx().clone();
            self.copy_log(&ctx);
        }
        (close, clear)
    }
}


