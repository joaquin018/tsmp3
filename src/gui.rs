//! Ventana nativa. Solo el hilo de la ventana accede a los controles.
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::Mutex,
    time::Duration,
};
use tsmp3_engine::youtube::video_id;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{
            Gdi::*,
            GdiPlus::{
                GdipCreateFromHDC, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI,
                GdipLoadImageFromStream, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
            },
        },
        System::{Com::CoTaskMemFree, LibraryLoader::GetModuleHandleW},
        UI::{
            Controls::{DRAWITEMSTRUCT, EM_SETCUEBANNER, ODS_SELECTED},
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{IUnknown_Vtbl, w},
};

const INPUT: i32 = 1;
const BUTTON: i32 = 2;
const UPDATE: u32 = WM_APP + 1;
const DONE: u32 = WM_APP + 2;
const DARK: u32 = 0x121212;
const CARD: u32 = 0x1a1a1a;
const LIGHT: u32 = 0xffffff;

struct State {
    id: String,
    image: Vec<u8>,
    message: String,
    busy: bool,
    failed: bool,
}
static STATE: Mutex<State> = Mutex::new(State {
    id: String::new(),
    image: Vec::new(),
    message: String::new(),
    busy: false,
    failed: false,
});

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn downloads() -> PathBuf {
    unsafe {
        let mut ptr = null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut ptr) == 0 {
            let mut len = 0;
            while *ptr.add(len) != 0 {
                len += 1
            }
            let path = OsString::from_wide(std::slice::from_raw_parts(ptr, len));
            CoTaskMemFree(ptr.cast());
            return path.into();
        }
    }
    PathBuf::from("downloads")
}

fn preview(id: String, target: usize) {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .new_agent();
    let Ok(mut resp) = agent
        .get(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
        .call()
    else {
        return;
    };
    let Ok(data) = resp
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
    else {
        return;
    };
    let mut state = STATE.lock().unwrap();
    if state.id == id {
        state.image = data;
        unsafe {
            PostMessageW(target as HWND, UPDATE, 0, 0);
        }
    }
}

fn draw_preview(dc: HDC, rect: RECT, jpeg: &[u8]) {
    unsafe {
        let stream = SHCreateMemStream(jpeg.as_ptr(), jpeg.len() as _);
        if stream.is_null() {
            return;
        }
        let mut img = null_mut();
        if GdipLoadImageFromStream(stream, &mut img) == 0 {
            let mut graphics = null_mut();
            if GdipCreateFromHDC(dc, &mut graphics) == 0 {
                GdipDrawImageRectI(
                    graphics,
                    img,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                );
                GdipDeleteGraphics(graphics);
            }
            GdipDisposeImage(img);
        }
        // SHCreateMemStream devuelve una referencia IStream propia.
        let vtable = *(stream as *const *const IUnknown_Vtbl);
        ((*vtable).Release)(stream);
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}
fn rounded(dc: HDC, r: RECT, radius: i32, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let old = SelectObject(dc, brush);
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        RoundRect(dc, r.left, r.top, r.right, r.bottom, radius * 2, radius * 2);
        SelectObject(dc, old);
        SelectObject(dc, pen);
        DeleteObject(brush);
    }
}
fn font(size: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            CLEARTYPE_QUALITY as _,
            0,
            w!("Segoe UI"),
        )
    }
}
fn text(dc: HDC, mut r: RECT, s: &str, size: i32, weight: i32, color: u32) {
    unsafe {
        let f = font(size, weight);
        let old = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, color);
        DrawTextW(
            dc,
            wide(s).as_ptr(),
            -1,
            &mut r,
            DT_CENTER | DT_NOPREFIX | DT_WORDBREAK | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
        DeleteObject(f);
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dest = BeginPaint(hwnd, &mut ps);
        let dc = CreateCompatibleDC(dest);
        let bitmap = CreateCompatibleBitmap(dest, 450, 680);
        let old = SelectObject(dc, bitmap);
        rounded(dc, rect(0, 0, 451, 681), 0, DARK);
        rounded(dc, rect(25, 30, 400, 620), 40, CARD);
        text(dc, rect(25, 67, 400, 48), "YouTube a MP3", 34, 600, LIGHT);
        text(
            dc,
            rect(25, 118, 400, 30),
            "Descarga audio",
            16,
            400,
            0x999999,
        );
        let state = STATE.lock().unwrap();
        let cover = rect(65, 166, 320, 240);
        rounded(dc, cover, 20, 0x262626);
        if !state.image.is_empty() {
            let clip = CreateRoundRectRgn(65, 166, 385, 406, 40, 40);
            SelectClipRgn(dc, clip);
            draw_preview(dc, cover, &state.image);
            SelectClipRgn(dc, null_mut());
            DeleteObject(clip);
        } else {
            text(dc, rect(65, 245, 320, 85), "♫", 60, 400, 0x595959);
        }
        rounded(dc, rect(65, 436, 320, 50), 12, 0x343434);
        rounded(dc, rect(67, 438, 316, 46), 10, DARK);
        text(
            dc,
            rect(60, 585, 330, 55),
            &state.message,
            14,
            400,
            if state.failed {
                0x8080ff
            } else if state.busy {
                0xaaaaaa
            } else {
                0x96df84
            },
        );
        drop(state);
        BitBlt(dest, 0, 0, 450, 680, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

fn start(hwnd: HWND) {
    let id = {
        let mut s = STATE.lock().unwrap();
        if s.busy {
            return;
        }
        if s.id.is_empty() {
            s.message = "Pega un enlace válido de YouTube".into();
            s.failed = true;
            unsafe {
                InvalidateRect(hwnd, null(), 0);
            }
            return;
        }
        s.busy = true;
        s.failed = false;
        s.message = "Convirtiendo a MP3…".into();
        s.id.clone()
    };
    unsafe {
        EnableWindow(GetDlgItem(hwnd, INPUT), 0);
        EnableWindow(GetDlgItem(hwnd, BUTTON), 0);
        InvalidateRect(hwnd, null(), 0);
    }
    let target = hwnd as usize;
    std::thread::spawn(move || {
        let result = super::download(&id, &downloads());
        let mut state = STATE.lock().unwrap();
        state.failed = result.is_err();
        state.message = match result {
            Ok(path) => format!("Guardado en {}", path.parent().unwrap_or(&path).display()),
            Err(e) => e.to_string(),
        };
        unsafe {
            PostMessageW(target as HWND, DONE, 0, 0);
        }
    });
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => paint(hwnd),
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                SetTextColor(wp as HDC, LIGHT);
                SetBkColor(wp as HDC, DARK);
                SetDCBrushColor(wp as HDC, DARK);
                return GetStockObject(DC_BRUSH) as _;
            }
            WM_DRAWITEM => {
                let item = &*(lp as *const DRAWITEMSTRUCT);
                let dc = item.hDC;
                let busy = STATE.lock().unwrap().busy;
                rounded(dc, rect(0, 0, 321, 56), 0, CARD);
                rounded(
                    dc,
                    item.rcItem,
                    12,
                    if busy || item.itemState & ODS_SELECTED != 0 {
                        0xcccccc
                    } else {
                        LIGHT
                    },
                );
                text(
                    dc,
                    rect(0, 15, 320, 35),
                    if busy {
                        "Descargando…"
                    } else {
                        "Descargar MP3"
                    },
                    18,
                    700,
                    0,
                );
                return 1;
            }
            WM_COMMAND if wp & 0xffff == BUTTON as usize && wp >> 16 == 0 => start(hwnd),
            WM_COMMAND if wp & 0xffff == INPUT as usize && wp >> 16 == EN_CHANGE as usize => {
                let mut buf = [0u16; 4096];
                let len = GetWindowTextW(GetDlgItem(hwnd, INPUT), buf.as_mut_ptr(), buf.len() as _);
                let raw = String::from_utf16_lossy(&buf[..len as usize]);
                let mut s = STATE.lock().unwrap();
                let id = video_id(&raw).unwrap_or_default();
                s.message.clear();
                if id != s.id {
                    s.id = id.into();
                    s.image.clear();
                    KillTimer(hwnd, 1);
                    if !id.is_empty() {
                        SetTimer(hwnd, 1, 220, None);
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            }
            WM_TIMER => {
                KillTimer(hwnd, 1);
                let id = STATE.lock().unwrap().id.clone();
                let target = hwnd as usize;
                std::thread::spawn(move || preview(id, target));
            }
            UPDATE | DONE => {
                if msg == DONE {
                    STATE.lock().unwrap().busy = false;
                    EnableWindow(GetDlgItem(hwnd, INPUT), 1);
                    EnableWindow(GetDlgItem(hwnd, BUTTON), 1);
                    SetFocus(GetDlgItem(hwnd, INPUT));
                }
                InvalidateRect(hwnd, null(), 0);
            }
            WM_CLOSE if STATE.lock().unwrap().busy => {
                MessageBoxW(
                    hwnd,
                    w!("Espera a que termine la descarga."),
                    w!("TSMP3"),
                    MB_OK,
                );
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

pub fn run() {
    unsafe {
        let mut token = 0;
        let startup = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        GdiplusStartup(&mut token, &startup, null_mut());
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            hIcon: LoadIconW(instance, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: w!("TSMP3"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let mut r = rect(0, 0, 450, 680);
        AdjustWindowRect(&mut r, style, 0);
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("TSMP3"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let child = WS_VISIBLE | WS_CHILD | WS_TABSTOP;
        let edit = CreateWindowExW(
            0,
            w!("EDIT"),
            null(),
            child | ES_AUTOHSCROLL as u32,
            80,
            451,
            290,
            24,
            hwnd,
            INPUT as _,
            instance,
            null(),
        );
        let f = font(16, 400);
        SendMessageW(edit, WM_SETFONT, f as _, 1);
        SendMessageW(edit, EM_SETCUEBANNER, 1, w!("URL del vídeo…") as _);
        CreateWindowExW(
            0,
            w!("BUTTON"),
            w!("Descargar MP3"),
            child | BS_OWNERDRAW as u32,
            65,
            508,
            320,
            55,
            hwnd,
            BUTTON as _,
            instance,
            null(),
        );
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(edit);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.wParam == 13 {
                start(hwnd);
            } else if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DeleteObject(f);
        GdiplusShutdown(token);
    }
}
