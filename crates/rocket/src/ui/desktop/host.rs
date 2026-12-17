//! Only reparent our own cpui window. Leave Explorer's styles and wallpaper alone.
use std::ptr::null_mut;
use windows_sys::{
    Win32::{
        Foundation::{GetLastError, HWND, POINT, RECT, SetLastError},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
            ScreenToClient,
        },
        UI::WindowsAndMessaging::*,
    },
    w,
};

pub fn title() -> String {
    format!("Rocket Widget · {}", std::process::id())
}

unsafe fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut id);
    }
    id
}

// Explorer hosts the desktop view under Progman or a WorkerW, depending on the shell build.
fn desktop() -> Option<HWND> {
    unsafe {
        let shell = GetShellWindow();
        if shell.is_null() {
            return None;
        }
        let mut host = shell;
        let mut worker = null_mut();
        loop {
            let view = FindWindowExW(host, null_mut(), w!("SHELLDLL_DefView"), std::ptr::null());
            if !view.is_null() && pid(view) == pid(shell) {
                return Some(view);
            }
            worker = FindWindowExW(null_mut(), worker, w!("WorkerW"), std::ptr::null());
            if worker.is_null() {
                return None;
            }
            host = worker;
        }
    }
}

pub struct Host {
    hwnd: HWND,
    parent: HWND,
    grab: Option<(i32, i32)>,
}

impl Host {
    pub fn attach(position: Option<(i32, i32)>) -> std::io::Result<Self> {
        let parent =
            desktop().ok_or_else(|| std::io::Error::other("Explorer desktop unavailable"))?;
        let name: Vec<_> = title().encode_utf16().chain([0]).collect();
        unsafe {
            let hwnd = FindWindowW(std::ptr::null(), name.as_ptr());
            if hwnd.is_null() || pid(hwnd) != std::process::id() {
                return Err(std::io::Error::other("widget handle unavailable"));
            }
            // winit reapplies its top-level style on first show.
            if IsWindowVisible(hwnd) == 0 {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            SetLastError(0);
            if SetWindowLongW(hwnd, GWL_STYLE, ((style & !WS_POPUP) | WS_CHILD) as i32) == 0
                && GetLastError() != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            SetLastError(0);
            if SetParent(hwnd, parent).is_null() && GetLastError() != 0 {
                let err = std::io::Error::last_os_error();
                SetWindowLongW(hwnd, GWL_STYLE, style as i32);
                return Err(err);
            }
            // Recreate the layered surface after moving into Explorer's desktop view.
            // A stale surface can pass hit testing while displaying only wallpaper.
            let flags = GetWindowLongW(hwnd, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED as i32;
            SetWindowLongW(hwnd, GWL_EXSTYLE, flags & !layered);
            SetWindowLongW(hwnd, GWL_EXSTYLE, flags | layered);
            if GetWindowLongW(hwnd, GWL_EXSTYLE) & layered == 0 {
                return Err(std::io::Error::other("layered widget unavailable"));
            }
            let host = Self {
                hwnd,
                parent,
                grab: None,
            };
            host.place(position.unwrap_or((48, 64)))?;
            Ok(host)
        }
    }

    pub fn attached(&self) -> bool {
        unsafe {
            IsWindow(self.hwnd) != 0
                && pid(self.hwnd) == std::process::id()
                && GetAncestor(self.hwnd, GA_PARENT) == self.parent
                && IsWindow(self.parent) != 0
        }
    }

    pub fn position(&self) -> Option<(i32, i32)> {
        let mut rect = RECT::default();
        (unsafe { GetWindowRect(self.hwnd, &mut rect) } != 0).then_some((rect.left, rect.top))
    }

    pub fn place(&self, (x, y): (i32, i32)) -> std::io::Result<()> {
        unsafe {
            let mut p = POINT { x, y };
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let mut r = RECT::default();
            if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut info) == 0
                || GetWindowRect(self.hwnd, &mut r) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            let area = info.rcWork;
            p.x = x.min(area.right - (r.right - r.left)).max(area.left);
            p.y = y.min(area.bottom - (r.bottom - r.top)).max(area.top);
            if ScreenToClient(self.parent, &mut p) == 0
                || SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    p.x,
                    p.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                ) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    // Store physical screen coordinates. The parent can start on a negative monitor.
    pub fn drag(&mut self, pressed: bool) -> Option<(i32, i32)> {
        if !pressed {
            return self.grab.take().and_then(|_| self.position());
        }
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) } != 0 {
            if let Some((dx, dy)) = self.grab {
                let _ = self.place((p.x - dx, p.y - dy));
            } else if let Some((x, y)) = self.position() {
                self.grab = Some((p.x - x, p.y - y));
            }
        }
        None
    }
}
