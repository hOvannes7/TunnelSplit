//! Значок в системном трее: меню «Открыть / Подключить–Отключить / Выход».
//!
//! События трея приходят не в поток окна, поэтому обработчики только кладут команды в очередь
//! и будят окно (`request_repaint`); «Открыть» дополнительно показывает окно напрямую через
//! Win32 — на случай, если скрытое окно не успеет обработать перерисовку.

use std::sync::{Arc, Mutex};

use eframe::egui;

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    Show,
    Toggle,
    Quit,
}

pub type Queue = Arc<Mutex<Vec<TrayCmd>>>;

#[cfg(windows)]
mod imp {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        toggle: MenuItem,
        icon_off: Icon,
        icon_on: Icon,
        last: Option<(bool, bool)>,
    }

    fn push(queue: &Queue, ctx: &egui::Context, cmd: TrayCmd) {
        queue.lock().unwrap_or_else(|e| e.into_inner()).push(cmd);
        ctx.request_repaint();
    }

    fn make(rgba: &[u8], size: u32) -> Option<Icon> {
        Icon::from_rgba(rgba.to_vec(), size, size).ok()
    }

    impl Tray {
        /// `off`/`on` — RGBA-иконки (отключено / подключено), квадратные, сторона `size`.
        pub fn new(
            ctx: &egui::Context,
            queue: Queue,
            off: &[u8],
            on: &[u8],
            size: u32,
        ) -> Option<Self> {
            let icon_off = make(off, size)?;
            let icon_on = make(on, size)?;

            let open = MenuItem::new("Открыть TunnelSplit", true, None);
            let toggle = MenuItem::new("Подключить", true, None);
            let quit = MenuItem::new("Выход", true, None);
            let menu = Menu::new();
            menu.append_items(&[&open, &toggle, &PredefinedMenuItem::separator(), &quit])
                .ok()?;
            let (open_id, toggle_id, quit_id) =
                (open.id().clone(), toggle.id().clone(), quit.id().clone());

            {
                let (q, c) = (queue.clone(), ctx.clone());
                MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                    let cmd = if e.id == open_id {
                        super::super::winshell::show_main_window();
                        TrayCmd::Show
                    } else if e.id == toggle_id {
                        TrayCmd::Toggle
                    } else if e.id == quit_id {
                        TrayCmd::Quit
                    } else {
                        return;
                    };
                    push(&q, &c, cmd);
                }));
            }
            {
                let (q, c) = (queue, ctx.clone());
                TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
                    TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                    | TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => {
                        super::super::winshell::show_main_window();
                        push(&q, &c, TrayCmd::Show);
                    }
                    _ => {}
                }));
            }

            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip("TunnelSplit — отключено")
                .with_icon(icon_off.clone())
                .build()
                .ok()?;
            Some(Self { icon, toggle, icon_off, icon_on, last: None })
        }

        /// Подгоняет иконку, подсказку и пункт меню под состояние.
        pub fn sync(&mut self, connected: bool, busy: bool) {
            if self.last == Some((connected, busy)) {
                return;
            }
            self.last = Some((connected, busy));
            let (text, tip) = match (connected, busy) {
                (true, _) => ("Отключить", "TunnelSplit — подключено"),
                (false, true) => ("Отключить", "TunnelSplit — подключаюсь…"),
                (false, false) => ("Подключить", "TunnelSplit — отключено"),
            };
            self.toggle.set_text(text);
            let _ = self.icon.set_tooltip(Some(tip));
            let _ = self.icon.set_icon(Some(if connected {
                self.icon_on.clone()
            } else {
                self.icon_off.clone()
            }));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct Tray;

    impl Tray {
        pub fn new(_: &egui::Context, _: Queue, _: &[u8], _: &[u8], _: u32) -> Option<Self> {
            None
        }
        pub fn sync(&mut self, _connected: bool, _busy: bool) {}
    }
}

pub use imp::Tray;
