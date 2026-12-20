//! Мелкие функции Windows для окна: «один экземпляр» и показ окна из трея.
//!
//! Повторный запуск (обычный, не от администратора) не может напрямую «достучаться» до окна
//! повышенного процесса — этому мешает UIPI. Поэтому первый экземпляр создаёт именованное
//! событие с доступом для низкого уровня целостности, а второй его просто взводит и выходит.

pub const WINDOW_TITLE: &str = "TunnelSplit";

#[cfg(windows)]
mod imp {
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, POINT, RECT,
    };
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, CreateRectRgn, DeleteObject, SetWindowRgn};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentProcessId, OpenEventW, SetEvent,
        WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    const MUTEX_NAME: &str = "Local\\TunnelSplit.SingleInstance";
    const EVENT_NAME: &str = "Local\\TunnelSplit.ShowWindow";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Держит мьютекс первого экземпляра, пока жив процесс.
    pub struct InstanceGuard {
        _mutex: usize,
    }

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            if self._mutex != 0 {
                // SAFETY: дескриптор получен из CreateMutexW и ещё не закрыт.
                unsafe {
                    CloseHandle(self._mutex as HANDLE);
                }
            }
        }
    }

    pub enum Instance {
        First(InstanceGuard),
        /// Уже запущен другой экземпляр — ему отправлен сигнал «показать окно».
        Other,
    }

    pub fn acquire() -> Instance {
        let name = wide(MUTEX_NAME);
        // SAFETY: обычные вызовы Win32 с корректными указателями на нуль-терминированную строку.
        unsafe {
            let h = CreateMutexW(null(), 0, name.as_ptr());
            let err = GetLastError();
            if h.is_null() {
                // доступ к мьютексу повышенного процесса запрещён — значит, он существует
                if err == ERROR_ACCESS_DENIED {
                    signal_existing();
                    return Instance::Other;
                }
                // не смогли создать по другой причине — не блокируем запуск
                return Instance::First(InstanceGuard { _mutex: 0 });
            }
            if err == ERROR_ALREADY_EXISTS {
                signal_existing();
                return Instance::Other;
            }
            Instance::First(InstanceGuard { _mutex: h as usize })
        }
    }

    fn signal_existing() {
        let name = wide(EVENT_NAME);
        // SAFETY: см. выше.
        unsafe {
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
            }
        }
    }

    /// Создаёт событие и запускает поток, который зовёт `on_show` на каждый сигнал.
    pub fn listen_for_show(on_show: impl Fn() + Send + 'static) {
        let name = wide(EVENT_NAME);
        // Все могут взводить событие; метка «низкая целостность» нужна, чтобы это мог и
        // не повышенный процесс.
        let sddl = wide("D:(A;;0x1F0003;;;WD)S:(ML;;NW;;;LW)");
        let handle: usize = unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = null_mut();
            let ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            );
            let attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: if ok != 0 { sd } else { null_mut() },
                bInheritHandle: 0,
            };
            CreateEventW(&attrs, 0, 0, name.as_ptr()) as usize
        };
        if handle == 0 {
            return;
        }
        std::thread::spawn(move || loop {
            // SAFETY: handle — валидный дескриптор события, живущий до конца процесса.
            let r = unsafe { WaitForSingleObject(handle as HANDLE, INFINITE) };
            if r != 0 {
                break;
            }
            on_show();
        });
    }

    /// Показывает и выводит на передний план окно TunnelSplit этого процесса.
    pub fn show_main_window() {
        let title = wide(super::WINDOW_TITLE);
        // SAFETY: см. выше.
        unsafe {
            let hwnd = FindWindowW(null(), title.as_ptr());
            if hwnd.is_null() {
                return;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId() {
                return;
            }
            ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
            SetForegroundWindow(hwnd);
        }
    }

    /// Срезает 1-пиксельную неклиентскую полосу сверху окна.
    ///
    /// winit для окна без системной рамки оставляет сверху 1px под тень окна
    /// (`undecorated_shadow`), и Windows 10 рисует эту полосу цветом акцента, пока окно
    /// активно. Регион окна начинаем на 1px ниже: полоса не рисуется, а клиентская
    /// область с нашим интерфейсом остаётся прежней.
    pub fn cut_top_strip() {
        static LAST: AtomicUsize = AtomicUsize::new(0);
        let title = wide(super::WINDOW_TITLE);
        // SAFETY: те же вызовы Win32, что и в show_main_window.
        unsafe {
            let hwnd = FindWindowW(null(), title.as_ptr());
            if hwnd.is_null() {
                return;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId() {
                return;
            }
            let mut wr: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut wr) == 0 {
                return;
            }
            let mut origin = POINT { x: 0, y: 0 };
            if ClientToScreen(hwnd, &mut origin) == 0 {
                return;
            }
            let dy = origin.y - wr.top;
            if dy <= 0 {
                return;
            }
            let w = wr.right - wr.left;
            let h = wr.bottom - wr.top;
            if w <= 0 || h <= dy {
                return;
            }
            let key = ((w as usize & 0xFFFF) << 32)
                | ((h as usize & 0xFFFF) << 16)
                | (dy as usize & 0xFFFF);
            if LAST.load(Ordering::Relaxed) == key {
                return;
            }
            let rgn = CreateRectRgn(0, dy, w, h);
            if rgn.is_null() {
                return;
            }
            if SetWindowRgn(hwnd, rgn, 1) == 0 {
                DeleteObject(rgn);
                return;
            }
            LAST.store(key, Ordering::Relaxed);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct InstanceGuard;

    pub enum Instance {
        First(InstanceGuard),
        #[allow(dead_code)]
        Other,
    }

    pub fn acquire() -> Instance {
        Instance::First(InstanceGuard)
    }

    pub fn listen_for_show(_on_show: impl Fn() + Send + 'static) {}

    pub fn show_main_window() {}

    pub fn cut_top_strip() {}
}

pub use imp::{acquire, cut_top_strip, listen_for_show, show_main_window, Instance};
