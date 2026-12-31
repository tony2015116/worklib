#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod archive;
mod demo;
#[cfg(windows)]
mod desktop;
mod fsx;
mod index;
mod intake;
#[cfg(windows)]
mod loader;
mod rules;
mod suggest;
#[cfg(test)]
mod tests;
mod web;

use clap::Parser;
use index::{Lib, Progress};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Parser)]
#[command(version, about = "工作文件管理系统：查找、分类和归档工作文件")]
struct Args {
    /// 总文件夹；不写时用上次设置的
    #[arg(long)]
    library: Option<String>,
    /// 用虚构数据试用
    #[arg(long)]
    demo: bool,
    /// 只在后台运行，不打开界面
    #[arg(long)]
    no_open: bool,
    /// 用浏览器显示界面，不开独立窗口
    #[arg(long)]
    browser: bool,
    #[arg(long, default_value_t = 8765)]
    port: u16,
    /// 要整理的文件或文件夹；把它们拖到程序图标上时由 Windows 填入
    paths: Vec<PathBuf>,
}

fn remember_path() -> Option<PathBuf> {
    let d = if cfg!(windows) { std::env::var_os("APPDATA")?.into() } else { PathBuf::from(std::env::var_os("HOME")?).join(".config") };
    Some(d.join("worklib").join("config.json"))
}

/// 是不是已经有一个在运行。
fn already_running(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let _ = write!(s, "GET /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let mut t = String::new();
    let _ = s.read_to_string(&mut t);
    t.ends_with("worklib")
}

/// 让已经在运行的程序显示窗口，并处理拖来的文件。返回它有没有独立窗口。
fn hand_over(port: u16, paths: &[String]) -> Result<bool, String> {
    let talk = |req: String| -> Result<String, String> {
        let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut t = vec![];
        s.read_to_end(&mut t).map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&t).into_owned())
    };
    let page = talk(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"))?;
    let token: String = page.split("const T=\"").nth(1).unwrap_or("").chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let body = serde_json::json!({ "paths": paths }).to_string();
    let r = talk(format!(
        "POST /api/show HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ))?;
    let r = r.split("\r\n\r\n").nth(1).unwrap_or("");
    match serde_json::from_str::<serde_json::Value>(r) {
        Ok(v) if v["error"].is_null() => Ok(v["window"] == true),
        Ok(v) if v["error"] != "没有这个功能" => Err(v["error"].as_str().unwrap_or("").into()),
        _ => Err("旧版程序还在运行。请先关掉它的黑色窗口，再打开新版。".into()),
    }
}

fn browse(port: u16) {
    let url = format!("http://127.0.0.1:{port}/");
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(&url).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
}

fn main() {
    if let Err(e) = real_main() {
        #[cfg(windows)]
        desktop::alert(&format!("启动失败：{e}"));
        eprintln!("启动失败：{e}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<(), String> {
    let a = Args::parse();
    let paths: Vec<String> =
        a.paths.iter().map(|p| std::path::absolute(p).unwrap_or(p.clone())).map(|p| fsx::plain(&p)).collect();
    if a.library.is_none() && !a.demo && already_running(a.port) {
        #[cfg(windows)]
        desktop::allow_front();
        println!("程序已经在运行，正在打开它。");
        if !hand_over(a.port, &paths)? && !a.no_open {
            browse(a.port);
        }
        return Ok(());
    }
    let server = tiny_http::Server::http(("127.0.0.1", a.port))
        .or_else(|_| tiny_http::Server::http(("127.0.0.1", 0)))
        .map_err(|e| e.to_string())?;
    let port = server.server_addr().to_ip().map(|x| x.port()).ok_or("没有可用端口")?;
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let remember = remember_path();
    let last = remember
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["library"].as_str().map(String::from));
    let app = Arc::new(web::App {
        lib: RwLock::new(None),
        items: RwLock::new(Arc::new(vec![])),
        prog: Mutex::new(Progress::default()),
        busy: AtomicBool::new(false),
        token: raw.iter().map(|b| format!("{b:02x}")).collect(),
        port,
        drops: Mutex::new(vec![]),
        dropped: Mutex::new(Default::default()),
        notify: Mutex::new(None),
        remember: Mutex::new(if a.demo || a.library.is_some() { None } else { remember.clone() }),
    });
    let mut problem = String::new();
    if a.demo {
        app.set_lib(demo::create()?)?;
        web::start_scan(&app)?;
    } else if let Some(root) = a.library.clone().or(last) {
        match Lib::open(&root, a.library.is_some()).and_then(|l| app.set_lib(l)) {
            Ok(()) => web::start_scan(&app)?,
            Err(e) => problem = e,
        }
    }
    if !paths.is_empty() && problem.is_empty() {
        if let Err(e) = web::take_paths(&app, paths) {
            problem = format!("{e}，设置好以后请重新拖一次");
        }
    }
    println!("工作文件管理系统正在运行：http://127.0.0.1:{port}/");
    println!("文件只在本机读取，不会上传。");
    if !problem.is_empty() {
        println!("提醒：{problem}");
        app.prog.lock().unwrap().done = problem;
    }
    #[cfg(windows)]
    if !a.no_open && !a.browser {
        let bg = app.clone();
        let h = std::thread::spawn(move || web::run(bg, server));
        let prefs = remember.map(|p| p.with_file_name("window.json"));
        if let Err(e) = desktop::run(app, prefs) {
            eprintln!("独立窗口打不开：{e}");
            browse(port);
            desktop::alert(&format!(
                "独立窗口打不开，已经改用浏览器显示。\n\n通常是电脑上缺少微软的 WebView2 运行环境，安装后重新打开就行。\n用完后，在“设置”里点“退出程序”。\n\n原因：{e}"
            ));
        }
        let _ = h.join();
        return Ok(());
    }
    if !a.no_open {
        browse(port);
    }
    web::run(app, server);
    Ok(())
}
