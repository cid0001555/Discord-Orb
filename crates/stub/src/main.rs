#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "windows")]
    windows::run();

    #[cfg(not(target_os = "windows"))]
    park_forever();
}

fn park_forever() -> ! {
    loop {
        std::thread::park();
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::mem::zeroed;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, SelectObject,
        SetBkMode, SetTextColor, UpdateWindow, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
        DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER,
        FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HBRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, LoadCursorW, PostQuitMessage, RegisterClassW, ShowWindow, TranslateMessage,
        CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, IDC_ARROW, MSG, SW_HIDE, SW_SHOWMINNOACTIVE,
        SW_SHOWNORMAL, WM_CLOSE, WM_DESTROY, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX,
        WS_OVERLAPPED, WS_SYSMENU,
    };

    const BG_COLOR: COLORREF = 0x002B_201C;
    const TEXT_PRIMARY: COLORREF = 0x00F3_EBE8;
    const TEXT_MUTED: COLORREF = 0x00AB_968E;

    static TITLE_WIDE: OnceLock<Vec<u16>> = OnceLock::new();
    static SUBTITLE_WIDE: OnceLock<Vec<u16>> = OnceLock::new();

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn run() {
        let title = std::env::var("QUESTRUNNER_WINDOW_TITLE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "QuestRunner Stub".to_string());

        let show_cmd = match std::env::var("QUESTRUNNER_WINDOW_MODE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "minimized" => SW_SHOWMINNOACTIVE,
            "hidden" => SW_HIDE,
            _ => SW_SHOWNORMAL,
        };

        let title_wide = TITLE_WIDE.get_or_init(|| to_wide(&title));
        SUBTITLE_WIDE.get_or_init(|| to_wide("Active placeholder process · Close to stop"));
        let class_name = to_wide("QuestRunnerStubWindow");

        unsafe {
            let hinstance = GetModuleHandleW(null());
            let bg_brush: HBRUSH = CreateSolidBrush(BG_COLOR);

            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: bg_brush,
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                title_wide.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                380,
                148,
                null_mut(),
                null_mut(),
                hinstance,
                null_mut(),
            );

            if hwnd.is_null() {
                if !bg_brush.is_null() {
                    DeleteObject(bg_brush);
                }
                super::park_forever();
            }

            ShowWindow(hwnd, show_cmd);
            UpdateWindow(hwnd);

            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if !bg_brush.is_null() {
                DeleteObject(bg_brush);
            }
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rect: RECT = zeroed();
                GetClientRect(hwnd, &mut rect);
                SetBkMode(hdc, TRANSPARENT as i32);

                let font_name = to_wide("Segoe UI");
                let title_font = CreateFontW(
                    -19,
                    0,
                    0,
                    0,
                    FW_SEMIBOLD as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    font_name.as_ptr(),
                );
                let sub_font = CreateFontW(
                    -13,
                    0,
                    0,
                    0,
                    FW_NORMAL as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    OUT_DEFAULT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_DONTCARE) as u32,
                    font_name.as_ptr(),
                );

                let mid_y = (rect.top + rect.bottom) / 2;
                let mut title_rect = RECT {
                    left: rect.left + 16,
                    top: mid_y - 30,
                    right: rect.right - 16,
                    bottom: mid_y + 2,
                };
                let mut sub_rect = RECT {
                    left: rect.left + 16,
                    top: mid_y + 6,
                    right: rect.right - 16,
                    bottom: mid_y + 28,
                };

                let prev_font = if !title_font.is_null() {
                    SelectObject(hdc, title_font)
                } else {
                    null_mut()
                };
                SetTextColor(hdc, TEXT_PRIMARY);
                if let Some(title) = TITLE_WIDE.get() {
                    let len = title.len().saturating_sub(1) as i32;
                    DrawTextW(
                        hdc,
                        title.as_ptr(),
                        len,
                        &mut title_rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }

                if !sub_font.is_null() {
                    SelectObject(hdc, sub_font);
                }
                SetTextColor(hdc, TEXT_MUTED);
                if let Some(sub) = SUBTITLE_WIDE.get() {
                    let len = sub.len().saturating_sub(1) as i32;
                    DrawTextW(
                        hdc,
                        sub.as_ptr(),
                        len,
                        &mut sub_rect,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }

                if !prev_font.is_null() {
                    SelectObject(hdc, prev_font);
                }
                if !title_font.is_null() {
                    DeleteObject(title_font);
                }
                if !sub_font.is_null() {
                    DeleteObject(sub_font);
                }

                EndPaint(hwnd, &ps);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
