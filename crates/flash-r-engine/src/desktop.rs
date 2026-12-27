use flash_r_common::log;
use flash_r_common::to_wide;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    LVM_GETBKCOLOR, LVM_GETEXTENDEDLISTVIEWSTYLE, LVM_GETTEXTBKCOLOR, LVM_SETBKCOLOR,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETTEXTBKCOLOR, LVS_EX_TRANSPARENTBKGND,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumChildWindows, EnumWindows, FindWindowExW,
    FindWindowW, GetClassNameW, GetShellWindow, HTTRANSPARENT, HWND_BOTTOM, RegisterClassW,
    SMTO_NORMAL, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageTimeoutW, SendMessageW, SetWindowPos,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};

pub const PANE_CLASS_NAME: &str = "FlashR_PaneClass";
const WM_SPAWN_WORKER: u32 = 0x052C;

struct FindState {
    def_view: HWND,
    def_view_parent: HWND,
    list_view: HWND,
    empty_top_worker: HWND,
    empty_child_worker: HWND,
    top_worker_after_defview: HWND,
    saw_defview_top: bool,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            def_view: HWND::default(),
            def_view_parent: HWND::default(),
            list_view: HWND::default(),
            empty_top_worker: HWND::default(),
            empty_child_worker: HWND::default(),
            top_worker_after_defview: HWND::default(),
            saw_defview_top: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SavedListViewStyles {
    hwnd: HWND,
    bk_color: isize,
    text_bk_color: isize,
    ex_style: isize,
}

pub struct DesktopHost {
    pub host_hwnd: HWND,
    #[allow(dead_code)]
    pub is_raised_desktop: bool,
    saved_styles: Option<SavedListViewStyles>,
}

impl DesktopHost {
    /// Locate or spawn the native `WorkerW` host behind desktop icons (Windows 10 & Windows 11 24H2+).
    pub fn attach() -> Result<Self, String> {
        let progman_cls = to_wide("Progman");
        let progman = unsafe {
            let h = FindWindowW(PCWSTR(progman_cls.as_ptr()), None).unwrap_or_default();
            if h.0.is_null() {
                GetShellWindow()
            } else {
                h
            }
        };
        if progman.0.is_null() {
            return Err("Could not locate Windows Progman / desktop shell window.".to_string());
        }

        // Ask Explorer to create the desktop WorkerW layer behind icons.
        for (wparam, lparam) in [(0x0Dusize, 0isize), (0x0Dusize, 1isize), (0usize, 0isize)] {
            let mut result = 0usize;
            unsafe {
                let _ = SendMessageTimeoutW(
                    progman,
                    WM_SPAWN_WORKER,
                    WPARAM(wparam),
                    LPARAM(lparam),
                    SMTO_NORMAL,
                    1000,
                    Some(&mut result),
                );
            }
        }

        let mut host = HWND::default();
        let mut raised = false;
        let mut found_list_view = HWND::default();

        for attempt in 0..40 {
            let mut st = FindState::default();
            unsafe {
                let _ = EnumWindows(
                    Some(enum_top_cb),
                    LPARAM((&mut st as *mut FindState) as isize),
                );
                let _ = EnumChildWindows(
                    Some(progman),
                    Some(enum_child_cb),
                    LPARAM((&mut st as *mut FindState) as isize),
                );
            }
            if !st.list_view.0.is_null() {
                found_list_view = st.list_view;
            }

            if !st.empty_child_worker.0.is_null() {
                // Windows 11 24H2+ raised desktop topology: WorkerW lives inside Progman.
                host = st.empty_child_worker;
                raised = true;
                break;
            }
            if !st.top_worker_after_defview.0.is_null() {
                // Classic Windows 10 / pre-24H2 sibling WorkerW behind SHELLDLL_DefView.
                host = st.top_worker_after_defview;
                raised = false;
                break;
            }
            if !st.empty_top_worker.0.is_null() {
                host = st.empty_top_worker;
                raised = false;
                break;
            }
            if attempt < 39 {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }

        if host.0.is_null() {
            log::warn("No empty WorkerW found; falling back to Progman host.");
            host = progman;
        }

        let saved_styles = if !found_list_view.0.is_null() {
            Some(apply_transparent_icons(found_list_view))
        } else {
            None
        };

        log::info(&format!(
            "Attached desktop host hwnd={:?} raised_desktop={}",
            host.0, raised
        ));

        Ok(Self {
            host_hwnd: host,
            is_raised_desktop: raised,
            saved_styles,
        })
    }

    pub fn restore_icon_styles(&mut self) {
        if let Some(s) = self.saved_styles.take() {
            unsafe {
                let _ = SendMessageW(s.hwnd, LVM_SETBKCOLOR, None, Some(LPARAM(s.bk_color)));
                let _ = SendMessageW(
                    s.hwnd,
                    LVM_SETTEXTBKCOLOR,
                    None,
                    Some(LPARAM(s.text_bk_color)),
                );
                let _ = SendMessageW(
                    s.hwnd,
                    LVM_SETEXTENDEDLISTVIEWSTYLE,
                    Some(WPARAM(LVS_EX_TRANSPARENTBKGND as usize)),
                    Some(LPARAM(s.ex_style & (LVS_EX_TRANSPARENTBKGND as isize))),
                );
            }
        }
    }

    pub fn create_pane(&self, x: i32, y: i32, w: i32, h: i32) -> Result<HWND, String> {
        register_pane_class();
        let cls = to_wide(PANE_CLASS_NAME);
        let title = to_wide("Flash-R Wallpaper");
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };

        let mut pt = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.host_hwnd, &mut pt);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                pt.x,
                pt.y,
                w.max(1),
                h.max(1),
                Some(self.host_hwnd),
                None,
                Some(hinst.into()),
                None,
            )
            .map_err(|e| format!("CreateWindowExW failed for wallpaper pane: {e}"))?
        };

        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                pt.x,
                pt.y,
                w.max(1),
                h.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        Ok(hwnd)
    }

    #[allow(dead_code)]
    pub fn position_pane(&self, hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
        let mut pt = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.host_hwnd, &mut pt);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                pt.x,
                pt.y,
                w.max(1),
                h.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

impl Drop for DesktopHost {
    fn drop(&mut self) {
        self.restore_icon_styles();
    }
}

pub fn destroy_pane(hwnd: HWND) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn apply_transparent_icons(list_view: HWND) -> SavedListViewStyles {
    unsafe {
        let bk = SendMessageW(list_view, LVM_GETBKCOLOR, None, None).0;
        let text_bk = SendMessageW(list_view, LVM_GETTEXTBKCOLOR, None, None).0;
        let ex_style = SendMessageW(list_view, LVM_GETEXTENDEDLISTVIEWSTYLE, None, None).0;

        // CLR_NONE (0xFFFFFFFF) makes icon label backgrounds transparent behind live video.
        let _ = SendMessageW(list_view, LVM_SETBKCOLOR, None, Some(LPARAM(-1)));
        let _ = SendMessageW(list_view, LVM_SETTEXTBKCOLOR, None, Some(LPARAM(-1)));
        let _ = SendMessageW(
            list_view,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            Some(WPARAM(LVS_EX_TRANSPARENTBKGND as usize)),
            Some(LPARAM(LVS_EX_TRANSPARENTBKGND as isize)),
        );

        SavedListViewStyles {
            hwnd: list_view,
            bk_color: bk,
            text_bk_color: text_bk,
            ex_style,
        }
    }
}

fn class_name_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn find_child_class(parent: HWND, cls: &str) -> HWND {
    let w = to_wide(cls);
    unsafe { FindWindowExW(Some(parent), None, PCWSTR(w.as_ptr()), None).unwrap_or_default() }
}

unsafe extern "system" fn enum_top_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let st = unsafe { &mut *(lparam.0 as *mut FindState) };
    let def = find_child_class(hwnd, "SHELLDLL_DefView");
    if !def.0.is_null() {
        st.def_view = def;
        st.def_view_parent = hwnd;
        st.saw_defview_top = true;
        let lv = find_child_class(def, "SysListView32");
        if !lv.0.is_null() {
            st.list_view = lv;
        }
        return BOOL(1);
    }
    if class_name_of(hwnd) == "WorkerW" {
        if st.saw_defview_top && st.top_worker_after_defview.0.is_null() {
            st.top_worker_after_defview = hwnd;
        }
        if st.empty_top_worker.0.is_null() {
            st.empty_top_worker = hwnd;
        }
    }
    BOOL(1)
}

unsafe extern "system" fn enum_child_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let st = unsafe { &mut *(lparam.0 as *mut FindState) };
    let cls = class_name_of(hwnd);
    if cls == "SHELLDLL_DefView" {
        st.def_view = hwnd;
        let lv = find_child_class(hwnd, "SysListView32");
        if !lv.0.is_null() {
            st.list_view = lv;
        }
    } else if cls == "WorkerW" && find_child_class(hwnd, "SHELLDLL_DefView").0.is_null() {
        st.empty_child_worker = hwnd;
    }
    BOOL(1)
}

fn register_pane_class() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let cls = to_wide(PANE_CLASS_NAME);
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(pane_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
    });
}

unsafe extern "system" fn pane_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const WM_NCHITTEST: u32 = 0x0084;
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
