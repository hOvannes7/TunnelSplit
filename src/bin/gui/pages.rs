//! Содержимое трёх вкладок.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{
    self, text::LayoutJob, Align, Color32, CornerRadius, FontFamily, FontId, Key, Layout, Margin,
    RichText, ScrollArea, Stroke, TextFormat, Ui,
};
use tunnelsplit::rules::{parse_pattern, Pattern, Route, SplitMode};
use tunnelsplit::tunnel::Level;

use super::engine::Conn;
use super::theme::{self, BtnKind, OrbState};
use super::{App, Page};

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
        format!("{v:.1} {}", UNITS[i])
    }
}

fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// Строка «название — значение» с выравниванием значения вправо.
fn kv(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(theme::muted(key));
        ui.with_layout(Layout::right_to_left(Align::Center), add);
    });
}

impl App {
    // ═══════════════════════ Подключение ═══════════════════════

    pub(super) fn page_connect(&mut self, ui: &mut Ui) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !self.admin {
                    theme::notice(ui, theme::WARN, |ui| {
                        ui.label(RichText::new("Нужны права администратора").strong());
                        ui.label(theme::muted(
                            "Без них нельзя создать сетевой адаптер. Перезапустите программу от имени администратора.",
                        ));
                        let ctx = ui.ctx().clone();
                        if theme::small_button(ui, "Перезапустить от администратора", BtnKind::Ghost, true)
                            .clicked()
                        {
                            self.restart_elevated(&ctx);
                        }
                    });
                }

                if self.profile.is_none() {
                    self.onboarding(ui);
                    return;
                }

                if let Some(err) = self.engine.last_error() {
                    theme::notice(ui, theme::ERROR, |ui| {
                        ui.label(RichText::new("Не удалось подключиться").strong());
                        ui.label(RichText::new(err).color(theme::TEXT).size(14.0));
                        ui.horizontal(|ui| {
                            if theme::small_button(ui, "Открыть журнал", BtnKind::Ghost, true).clicked() {
                                self.page = Page::Log;
                            }
                            if theme::small_button(ui, "Скрыть", BtnKind::Ghost, true).clicked() {
                                self.engine.clear_error();
                            }
                        });
                    });
                }

                self.status_block(ui);
                ui.add_space(4.0);
                self.summary_card(ui);
            });
    }

    fn onboarding(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        theme::title(ui, "Добавьте профиль");
        ui.label(theme::muted(
            "TunnelSplit подключается к вашему серверу WireGuard. Нужен файл профиля .conf, который вы уже используете в обычном клиенте.",
        ));
        theme::card(ui, |ui| {
            ui.label(RichText::new("Перетащите файл .conf в это окно").strong());
            ui.label(theme::small_muted("или укажите путь к нему вручную:"));
            self.import_row(ui);

            if !self.conf_candidates.is_empty() {
                ui.add_space(4.0);
                ui.label(theme::small_muted("Найдено на этом компьютере:"));
                let found: Vec<PathBuf> = self.conf_candidates.clone();
                for p in found {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if theme::small_button(ui, &name, BtnKind::Ghost, true)
                        .on_hover_text(p.display().to_string())
                        .clicked()
                    {
                        self.import_profile(&p);
                    }
                }
            }
        });
    }

    /// Поле «путь к .conf» + кнопка.
    fn import_row(&mut self, ui: &mut Ui) {
        let mut submit = false;
        if cfg!(windows) {
            let waiting = self.pick_rx.is_some();
            if theme::small_button(ui, "Выбрать файл…", BtnKind::Primary, !waiting).clicked() {
                let ctx = ui.ctx().clone();
                self.pick_conf(&ctx);
            }
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 112.0).max(120.0);
            let te = ui.add_sized(
                [w, 36.0],
                egui::TextEdit::singleline(&mut self.conf_path)
                    .hint_text(r"C:\Users\...\profile.conf")
                    .margin(Margin::symmetric(10, 8)),
            );
            if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            }
            if theme::small_button(ui, "Загрузить", BtnKind::Primary, true).clicked() {
                submit = true;
            }
        });
        if let Some(e) = &self.import_err {
            ui.label(RichText::new(e).color(theme::ERROR).size(13.0));
        }
        if submit {
            self.import_from_input();
        }
    }

    fn status_block(&mut self, ui: &mut Ui) {
        let conn = self.engine.conn();
        let t = self.started.elapsed().as_secs_f64();

        let (orb, title, color) = match conn {
            Conn::Disconnected => (OrbState::Off, "Отключено", theme::TEXT),
            Conn::Connecting => (OrbState::Busy, "Подключение…", theme::VPN),
            Conn::Connected => (OrbState::On, "Подключено", theme::ACCENT),
            Conn::Disconnecting => (OrbState::Busy, "Отключение…", theme::VPN),
        };

        ui.add_space(6.0);
        let can_click = matches!(conn, Conn::Disconnected | Conn::Connected | Conn::Connecting);
        let orb_resp = theme::orb(ui, orb, t, can_click);
        let mut toggle = orb_resp.clicked();

        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).size(28.0).strong().color(color));
            match conn {
                Conn::Disconnected => {
                    ui.label(theme::muted("Нажмите, чтобы подключиться"));
                }
                Conn::Connecting => {
                    let slow = self
                        .engine
                        .connecting_for()
                        .map(|d| d > Duration::from_secs(15))
                        .unwrap_or(false);
                    if slow {
                        ui.label(
                            RichText::new("Сервер долго не отвечает — подробности в журнале")
                                .color(theme::WARN),
                        );
                    } else {
                        ui.label(theme::muted("Жду ответа сервера"));
                    }
                }
                Conn::Connected => {
                    let up = self.engine.uptime().map(fmt_duration).unwrap_or_default();
                    ui.label(RichText::new(up).size(17.0).monospace().color(theme::TEXT));
                }
                Conn::Disconnecting => {
                    ui.label(theme::muted("Закрываю туннель"));
                }
            }
        });

        ui.add_space(10.0);
        let (label, kind, enabled) = match conn {
            Conn::Disconnected => ("Подключиться", BtnKind::Primary, self.admin),
            Conn::Connecting => ("Отменить", BtnKind::Danger, true),
            Conn::Connected => ("Отключиться", BtnKind::Danger, true),
            Conn::Disconnecting => ("Отключаюсь…", BtnKind::Ghost, false),
        };
        if theme::button(ui, label, kind, enabled).clicked() {
            toggle = true;
        }

        if toggle {
            match conn {
                Conn::Disconnected => self.connect(),
                Conn::Connecting | Conn::Connected => self.disconnect(),
                Conn::Disconnecting => {}
            }
        }
    }

    fn summary_card(&mut self, ui: &mut Ui) {
        let conn = self.engine.conn();
        let (n_vpn, n_direct) = self.rules.counts();
        let rest = self.settings.mode.unwrap_or(SplitMode::AllExcept);
        let endpoint = self
            .profile
            .as_ref()
            .map(|p| p.endpoint.clone())
            .unwrap_or_default();

        theme::card(ui, |ui| {
            kv(ui, "Сервер WireGuard", |ui| {
                ui.label(RichText::new(&endpoint).monospace());
            });
            theme::divider(ui);
            kv(ui, "Остальной трафик", |ui| match rest {
                SplitMode::AllExcept => theme::pill(ui, "через туннель", theme::VPN),
                SplitMode::OnlyListed => theme::pill(ui, "прямое подключение", theme::DIRECT),
            });
            theme::divider(ui);
            kv(ui, "Свои правила", |ui| {
                ui.label(format!("{n_vpn} туннель · {n_direct} прямо"));
            });
            if conn == Conn::Connected {
                use std::sync::atomic::Ordering::Relaxed;
                theme::divider(ui);
                kv(ui, "Трафик", |ui| {
                    ui.label(format!(
                        "{} принято · {} отправлено",
                        fmt_bytes(self.engine.stats.rx_bytes.load(Relaxed)),
                        fmt_bytes(self.engine.stats.tx_bytes.load(Relaxed))
                    ));
                });
            }
        });
        if ui
            .add(egui::Label::new(theme::small_muted("Настроить сайты →")).sense(egui::Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.page = Page::Sites;
        }
    }

    // ═══════════════════════ Журнал ═══════════════════════

    pub(super) fn page_log(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            theme::title(ui, "Журнал");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::small_button(ui, "Очистить", BtnKind::Ghost, true).clicked() {
                    self.engine.clear_lines();
                }
                if theme::small_button(ui, "Копировать", BtnKind::Ghost, true).clicked() {
                    let text: String = self
                        .engine
                        .lines()
                        .iter()
                        .map(|l| format!("{} {}\n", l.time, l.text))
                        .collect();
                    ui.ctx().copy_text(text);
                    self.toast("Журнал скопирован");
                }
            });
        });

        let lines = self.engine.lines();
        let footer_h = 24.0;
        let height = (ui.available_height() - footer_h).max(80.0);

        egui::Frame::new()
            .fill(Color32::from_rgb(0x0A, 0x0E, 0x12))
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height - 26.0);
                if lines.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(theme::muted("Здесь появятся события подключения"));
                    });
                    return;
                }
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        for l in &lines {
                            let color = match l.level {
                                Level::Info => Color32::from_rgb(0xC3, 0xCA, 0xD4),
                                Level::Warn => theme::WARN,
                                Level::Error => theme::ERROR,
                            };
                            let mut job = LayoutJob::default();
                            job.wrap.max_width = ui.available_width();
                            job.append(
                                &format!("{}  ", l.time),
                                0.0,
                                TextFormat {
                                    font_id: FontId::new(12.5, FontFamily::Monospace),
                                    color: theme::MUTED,
                                    ..Default::default()
                                },
                            );
                            job.append(
                                &l.text,
                                0.0,
                                TextFormat {
                                    font_id: FontId::new(13.0, FontFamily::Monospace),
                                    color,
                                    ..Default::default()
                                },
                            );
                            ui.label(job);
                        }
                    });
            });
        ui.label(theme::small_muted(format!(
            "Файл: {}",
            self.engine.log_file().display()
        )));
    }

    // ═══════════════════════ Сайты ═══════════════════════

    pub(super) fn page_sites(&mut self, ui: &mut Ui) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::title(ui, "Сайты");
                ui.label(theme::muted(
                    "Что идёт через туннель, а что — через прямое подключение. Изменения применяются сразу.",
                ));

                // 1. что делать с остальным
                theme::card(ui, |ui| {
                    theme::section_label(ui, "Весь остальной трафик", None);
                    let mut mode = self.settings.mode.unwrap_or(SplitMode::AllExcept);
                    let changed = theme::segmented(
                        ui,
                        &mut mode,
                        &[
                            (SplitMode::AllExcept, "Через туннель"),
                            (SplitMode::OnlyListed, "Прямое подключение"),
                        ],
                    );
                    ui.label(theme::small_muted(match mode {
                        SplitMode::AllExcept => {
                            "Всё идёт через туннель. Исключения — в списке «Прямое подключение»."
                        }
                        SplitMode::OnlyListed => {
                            "Всё идёт через прямое подключение. Через туннель — только сайты из списка «Через туннель»."
                        }
                    }));
                    if changed {
                        self.settings.mode = Some(mode);
                        self.save_settings();
                    }
                });

                self.site_list(ui, Route::Vpn);
                self.site_list(ui, Route::Direct);
                self.profile_card(ui);
                self.options_card(ui);
                ui.add_space(8.0);
            });
    }

    fn site_list(&mut self, ui: &mut Ui, route: Route) {
        let (label, dot, hint, redundant) = match route {
            Route::Vpn => (
                "Всегда через туннель",
                theme::VPN,
                "Эти сайты и их поддомены всегда идут через туннель.",
                (self.settings.mode == Some(SplitMode::AllExcept))
                    .then_some("Сейчас и так всё идёт через туннель — список пригодится, если выбрать «Прямое подключение» выше."),
            ),
            Route::Direct => (
                "Всегда через прямое подключение",
                theme::DIRECT,
                "Эти сайты и поддомены всегда идут через прямое подключение.",
                (self.settings.mode == Some(SplitMode::OnlyListed))
                    .then_some("Сейчас и так всё идёт через прямое подключение — список пригодится, если выбрать «Через туннель» выше."),
            ),
        };

        // данные строк считаем заранее, чтобы не держать заимствование self
        let rows: Vec<(String, String, Color32)> = self
            .rules
            .with_route(route)
            .map(|r| {
                let (info, color) = self.site_info(&r.pattern, route);
                (r.pattern.clone(), info, color)
            })
            .collect();

        let mut submit = false;
        let mut remove: Option<String> = None;

        theme::card(ui, |ui| {
            theme::section_label(ui, label, Some(dot));
            ui.label(theme::small_muted(hint));

            ui.horizontal(|ui| {
                let w = (ui.available_width() - 106.0).max(120.0);
                let (input, id) = match route {
                    Route::Vpn => (&mut self.vpn_input, "vpn_input"),
                    Route::Direct => (&mut self.direct_input, "direct_input"),
                };
                let te = ui.add_sized(
                    [w, 36.0],
                    egui::TextEdit::singleline(input)
                        .id_salt(id)
                        .hint_text("example.com или 10.0.0.0/8")
                        .margin(Margin::symmetric(10, 8)),
                );
                if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                    te.request_focus();
                }
                if theme::small_button(ui, "Добавить", BtnKind::Ghost, true).clicked() {
                    submit = true;
                }
            });

            let err = match route {
                Route::Vpn => &self.vpn_err,
                Route::Direct => &self.direct_err,
            };
            if let Some(e) = err {
                ui.label(RichText::new(e).color(theme::ERROR).size(13.0));
            }

            if rows.is_empty() {
                ui.add_space(2.0);
                ui.label(theme::small_muted("Список пуст"));
            }
            for (i, (pattern, info, color)) in rows.iter().enumerate() {
                if i > 0 {
                    theme::divider(ui);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(30.0);
                    ui.label(RichText::new(pattern).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::close_button(ui).clicked() {
                            remove = Some(pattern.clone());
                        }
                        ui.label(RichText::new(info).size(12.5).color(*color));
                    });
                });
            }

            if let Some(note) = redundant {
                ui.add_space(2.0);
                ui.label(theme::small_muted(note));
            }
        });

        if let Some(p) = remove {
            self.remove_site(&p);
        }
        if submit {
            self.add_site(route);
        }
    }

    /// Подпись справа в строке: сколько IP нашли у домена и т.п.
    fn site_info(&self, pattern: &str, route: Route) -> (String, Color32) {
        match parse_pattern(pattern) {
            Ok(Pattern::Cidr(net)) => {
                if net.prefix_len() == 32 {
                    ("IP-адрес".into(), theme::MUTED)
                } else {
                    ("сеть".into(), theme::MUTED)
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
                            format!("{} IP (IPv6: {v6})", r.ips.len())
                        } else {
                            format!("{} IP", r.ips.len())
                        };
                        (text, theme::MUTED)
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
                        Route::Direct => "«Прямое подключение»",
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

    fn profile_card(&mut self, ui: &mut Ui) {
        theme::card(ui, |ui| {
            theme::section_label(ui, "Профиль WireGuard", None);
            if let Some(p) = &self.profile {
                kv(ui, "Сервер WireGuard", |ui| {
                    ui.label(RichText::new(&p.endpoint).monospace());
                });
                kv(ui, "Адрес в туннеле", |ui| {
                    ui.label(RichText::new(&p.address).monospace());
                });
            } else {
                ui.label(theme::muted("Профиль не загружен"));
            }
            ui.label(theme::small_muted(
                "Чтобы заменить профиль, выберите файл .conf, перетащите его в окно или вставьте путь:",
            ));
            self.import_row(ui);
        });
    }

    fn options_card(&mut self, ui: &mut Ui) {
        let mut changed = false;
        theme::card(ui, |ui| {
            theme::section_label(ui, "Дополнительно", None);
            let mut auto = self.settings.auto_connect;
            if ui
                .checkbox(&mut auto, "Подключаться при запуске программы")
                .changed()
            {
                self.settings.auto_connect = auto;
                changed = true;
            }
            if cfg!(windows) {
                let mut autostart = self.settings.autostart;
                if ui
                    .checkbox(&mut autostart, "Запускать при входе в Windows")
                    .changed()
                {
                    self.apply_autostart(autostart);
                    changed = true;
                }
            }
            let mut restore = self.settings.restore_wireguard;
            if ui
                .checkbox(&mut restore, "Возвращать официальный WireGuard после отключения")
                .changed()
            {
                self.settings.restore_wireguard = restore;
                changed = true;
            }
            ui.label(theme::small_muted(
                "На время работы TunnelSplit официальная служба WireGuard с тем же адресом приостанавливается.",
            ));
            ui.add_space(4.0);
            ui.label(theme::small_muted(
                "Сайты определяются по DNS (включая поддомены www, api, cdn и т. п.). Если в браузере включён «Безопасный DNS» (DoH), он может обходить системный DNS — для точной работы списка его лучше отключить. Ресурсы на других доменах (например, картинки на отдельном домене) добавляйте в список отдельно.",
            ));
        });
        if changed {
            self.save_settings();
        }
    }
}
