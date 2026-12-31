//! 让程序保持单个 exe：把微软的 WebView2Loader.dll 带在程序里，用到时才放出来加载。
//! 这里定义的同名函数代替了链接库里的入口，所以启动时不需要旁边有 dll。
use std::ffi::{CString, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;

const DLL: &[u8] = include_bytes!("../assets/WebView2Loader.dll");
const FAIL: i32 = 0x8007007Eu32 as i32; // 找不到模块

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(m: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("worklib")
}

fn module() -> usize {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let p = data_dir().join("WebView2Loader.dll");
        // 每次都核对内容，不加载被改过的文件
        if std::fs::read(&p).ok().as_deref() != Some(DLL) {
            let _ = std::fs::create_dir_all(data_dir());
            if crate::fsx::write_atomic(&p, DLL).is_err() || std::fs::read(&p).ok().as_deref() != Some(DLL) {
                return 0;
            }
        }
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        unsafe { LoadLibraryW(w.as_ptr()) as usize }
    })
}

fn find(name: &str) -> Option<*mut c_void> {
    let m = module() as *mut c_void;
    let n = CString::new(name).ok()?;
    let f = if m.is_null() { m } else { unsafe { GetProcAddress(m, n.as_ptr()) } };
    (!f.is_null()).then_some(f)
}

macro_rules! forward {
    ($($name:ident($($a:ident: $t:ty),*);)*) => {$(
        #[unsafe(no_mangle)]
        #[allow(non_snake_case)]
        unsafe extern "system" fn $name($($a: $t),*) -> i32 {
            match find(stringify!($name)) {
                Some(f) => unsafe { std::mem::transmute::<*mut c_void, unsafe extern "system" fn($($t),*) -> i32>(f)($($a),*) },
                None => FAIL,
            }
        }
    )*};
}
forward! {
    CreateCoreWebView2EnvironmentWithOptions(folder: *const u16, data: *const u16, opt: *mut c_void, done: *mut c_void);
    CreateCoreWebView2Environment(done: *mut c_void);
    GetAvailableCoreWebView2BrowserVersionString(folder: *const u16, out: *mut *mut u16);
    GetAvailableCoreWebView2BrowserVersionStringWithOptions(folder: *const u16, opt: *mut c_void, out: *mut *mut u16);
    CompareBrowserVersions(a: *const u16, b: *const u16, out: *mut i32);
}
