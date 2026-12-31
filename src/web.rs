//! 本机网页服务。只监听 127.0.0.1，所有接口都要带网页里的一次性口令。
use crate::fsx::{self, long, plain};
use crate::index::{self, Item, LIB, Lib, Progress, Query, Res, es};
use crate::rules::Rules;
use crate::{archive, demo, intake, suggest};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../assets/index.html");

pub struct App {
    pub lib: RwLock<Option<Arc<Lib>>>,
    pub items: RwLock<Arc<Vec<Item>>>,
    pub prog: Mutex<Progress>,
    /// 扫描、归档、撤销一次只做一件
    pub busy: AtomicBool,
    pub token: String,
    pub port: u16,
    /// 记住总文件夹位置的文件；试用示例时为空
    pub remember: Mutex<Option<PathBuf>>,
    /// 正在进行的网页拖入
    pub drops: Mutex<Vec<Drop1>>,
    /// 拖到程序图标上的处理结果，等网页来取
    pub dropped: Mutex<std::collections::VecDeque<intake::Outcome>>,
    /// 有桌面窗口时，把进展告诉它
    pub notify: Mutex<Option<Notify>>,
}

pub type Notify = Box<dyn Fn(Note) + Send>;

#[cfg_attr(not(windows), allow(dead_code))]
pub enum Note {
    Show,
    Quit,
    Busy,
    Done(Result<intake::Outcome, String>),
}

pub struct Drop1 {
    id: u64,
    tray: String,
    names: Vec<String>,
    got: Vec<usize>,
    skipped: Vec<(String, String)>,
}

struct Busy<'a>(&'a AtomicBool);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl App {
    fn lib(&self) -> Res<Arc<Lib>> {
        self.lib.read().unwrap().clone().ok_or("还没有设置总文件夹".into())
    }
    fn lock(&self) -> Res<Busy<'_>> {
        if self.busy.swap(true, Ordering::SeqCst) { Err("正在扫描或归档，请稍等".into()) } else { Ok(Busy(&self.busy)) }
    }
    /// 告诉桌面窗口；没有桌面窗口时返回 false。
    fn tell(&self, n: Note) -> bool {
        self.notify.lock().unwrap().as_ref().map(|f| f(n)).is_some()
    }
    /// 等扫描结束再拿锁，最多等十分钟。
    fn lock_wait(&self) -> Res<Busy<'_>> {
        for _ in 0..3000 {
            if let Ok(b) = self.lock() {
                return Ok(b);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        Err("程序一直在忙，请稍后再试".into())
    }
    /// 重新载入条目并更新 CSV。返回值是给用户看的提醒。
    pub fn refresh(&self, export: bool) -> Res<Option<String>> {
        let lib = self.lib()?;
        let items = Arc::new(lib.load_items()?);
        *self.items.write().unwrap() = items.clone();
        Ok(if export { lib.export(&items).err() } else { None })
    }
    pub fn set_lib(&self, lib: Lib) -> Res<()> {
        *self.lib.write().unwrap() = Some(Arc::new(lib));
        self.refresh(false).map(|_| ())
    }
}

pub fn start_scan(app: &Arc<App>) -> Res<()> {
    let old = app.lib()?;
    if app.busy.swap(true, Ordering::SeqCst) {
        return Err("正在扫描或归档，请稍等".into());
    }
    {
        let mut p = app.prog.lock().unwrap();
        *p = Progress { running: true, queued: p.queued, stage: "准备扫描".into(), ..Default::default() };
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let _b = Busy(&app.busy);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Res<String> {
            // 重新读规则文件，用户可能刚改过
            let lib = Lib::open(&old.root, false)?;
            app.set_lib(lib)?;
            let msg = index::scan(&*app.lib()?, &app.prog)?;
            Ok(match app.refresh(true)? {
                Some(w) => format!("{msg}。{w}"),
                None => msg,
            })
        }))
        .unwrap_or_else(|_| Err("扫描意外中断，索引没有改动".into()));
        let mut p = app.prog.lock().unwrap_or_else(|e| e.into_inner());
        p.running = false;
        p.done = r.unwrap_or_else(|e| format!("扫描失败：{e}"));
    });
    Ok(())
}

/// 处理拖到程序图标上的文件。
pub fn take_paths(app: &Arc<App>, paths: Vec<String>) -> Res<()> {
    app.lib()?;
    app.prog.lock().unwrap().queued += 1;
    app.tell(Note::Busy);
    let app = app.clone();
    std::thread::spawn(move || {
        let run = || -> Res<intake::Outcome> {
            let _b = app.lock_wait()?;
            {
                let mut p = app.prog.lock().unwrap();
                *p = Progress { running: true, queued: p.queued, stage: "正在整理拖入的文件".into(), ..Default::default() };
            }
            let lib = app.lib()?;
            let tray = intake::open_tray(&lib)?;
            let (got, no) = intake::copy_paths(&lib, &tray, &paths);
            let mut o = intake::finish(&lib, &tray, &got, no)?;
            o.warn = app.refresh(true)?.unwrap_or_default();
            Ok(o)
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err("程序内部出错".into()));
        let mut p = app.prog.lock().unwrap_or_else(|e| e.into_inner());
        p.running = false;
        p.queued -= 1;
        match &r {
            Ok(o) => app.dropped.lock().unwrap().push_back(o.clone()),
            Err(e) => p.done = format!("拖入的文件没有整理：{e}"),
        }
        drop(p);
        app.tell(Note::Done(r));
    });
    Ok(())
}

pub fn run(app: Arc<App>, server: Server) {
    let server = Arc::new(server);
    let hs: Vec<_> = (0..4)
        .map(|_| {
            let (s, a) = (server.clone(), app.clone());
            std::thread::spawn(move || {
                while let Ok(rq) = s.recv() {
                    handle(&a, rq);
                }
            })
        })
        .collect();
    for h in hs {
        let _ = h.join();
    }
}

fn header(rq: &Request, name: &str) -> String {
    rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.to_string()).unwrap_or_default()
}
fn hd(k: &str, v: &str) -> Header {
    Header::from_bytes(k, v).unwrap()
}

fn handle(app: &Arc<App>, mut rq: Request) {
    let host = header(&rq, "Host");
    let local = [format!("127.0.0.1:{}", app.port), format!("localhost:{}", app.port)].contains(&host);
    let url = rq.url().split('?').next().unwrap_or("").to_string();
    if !local {
        let _ = rq.respond(Response::from_string("forbidden").with_status_code(403));
        return;
    }
    if rq.method() == &Method::Get && url == "/" {
        let r = Response::from_string(PAGE.replace("@TOKEN@", &app.token))
            .with_header(hd("Content-Type", "text/html; charset=utf-8"))
            .with_header(hd("Cache-Control", "no-store"))
            .with_header(hd("X-Frame-Options", "DENY"))
            .with_header(hd("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src data:; frame-ancestors 'none'"));
        let _ = rq.respond(r);
        return;
    }
    if rq.method() == &Method::Get && url == "/ping" {
        let _ = rq.respond(Response::from_string("worklib"));
        return;
    }
    if rq.method() != &Method::Post || header(&rq, "X-Token") != app.token {
        let _ = rq.respond(Response::from_string("forbidden").with_status_code(403));
        return;
    }
    if url == "/api/drop_put" {
        let out = drop_put(app, &mut rq).map_or_else(|e| json!({ "error": e }), |_| json!({}));
        let _ = rq.respond(Response::from_string(out.to_string()).with_header(hd("Content-Type", "application/json; charset=utf-8")));
        return;
    }
    let mut body = String::new();
    let read = rq.as_reader().take(8 << 20).read_to_string(&mut body);
    let out = match read.map_err(es).and_then(|_| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| api(app, &url, if body.is_empty() { "{}" } else { &body })))
            .unwrap_or_else(|_| Err("程序内部出错".into()))
    }) {
        Ok(v) => v,
        Err(e) => json!({ "error": e }),
    };
    let _ = rq.respond(Response::from_string(out.to_string()).with_header(hd("Content-Type", "application/json; charset=utf-8")));
}

fn de<T: for<'a> Deserialize<'a>>(b: &str) -> Res<T> {
    serde_json::from_str(b).map_err(|e| format!("请求有误：{e}"))
}

/// 去掉“复制为路径”带的引号和结尾的斜杠。
fn tidy(p: &str) -> String {
    let t = p.trim().trim_matches('"').trim();
    let c = t.trim_end_matches(['\\', '/']);
    if c.ends_with(':') { format!("{c}\\") } else if c.is_empty() { t.into() } else { c.into() }
}

/// 收一个拖进网页的文件，边收边写，不占内存。
fn drop_put(app: &Arc<App>, rq: &mut Request) -> Res<()> {
    let num = |k: &str| header(rq, k).parse::<u64>().map_err(|_| "请求有误".to_string());
    let (id, n, size, mtime) = (num("X-Drop")?, num("X-Index")? as usize, num("X-Size")?, num("X-Mtime")?);
    let lib = app.lib()?;
    let (tray, rel) = {
        let d = app.drops.lock().unwrap();
        let d = d.iter().find(|d| d.id == id).ok_or("这次拖入已经结束")?;
        (d.tray.clone(), d.names.get(n).cloned().ok_or("请求有误")?)
    };
    if intake::refuse(&lib, &rel, None).is_some() {
        return Err("这个文件不能收".into());
    }
    intake::put(&lib, &tray, &rel, &mut rq.as_reader(), size, mtime as i64)?;
    if let Some(d) = app.drops.lock().unwrap().iter_mut().find(|d| d.id == id) {
        d.got.push(n);
    }
    Ok(())
}

fn api(app: &Arc<App>, url: &str, b: &str) -> Res<Value> {
    match url {
        "/api/state" => state(app),
        "/api/setup" => {
            #[derive(Deserialize)]
            struct S {
                library: String,
                sources: Vec<String>,
                skip: Vec<String>,
                /// 从别的规则文件导入，空表示不导入
                #[serde(default)]
                rules_from: String,
            }
            let s: S = de(b)?;
            {
                let _g = app.lock()?;
                let root = tidy(&s.library);
                let list = |v: &[String]| {
                    let mut o: Vec<String> = vec![];
                    for x in v.iter().map(|x| tidy(x)).filter(|x| !x.is_empty()) {
                        if !o.iter().any(|y| fsx::key(y) == fsx::key(&x)) {
                            o.push(x);
                        }
                    }
                    o
                };
                let (sources, skip) = (list(&s.sources), list(&s.skip));
                for (n, x) in sources.iter().enumerate() {
                    if !Path::new(x).is_absolute() || !long(Path::new(x)).is_dir() {
                        return Err(format!("找不到这个文件夹：{x}"));
                    }
                    if fsx::is_within(&root, x) || fsx::is_within(x, &root) {
                        return Err(format!("总文件夹要和现有文件夹分开，不能互相包含：{x}"));
                    }
                    if sources.iter().enumerate().any(|(m, y)| m != n && fsx::is_within(x, y)) {
                        return Err(format!("这个文件夹已经包含在另一个里面：{x}"));
                    }
                }
                let from = tidy(&s.rules_from);
                let import = if from.is_empty() {
                    None
                } else {
                    let t = if from == "通用" {
                        crate::rules::DEFAULT.to_string()
                    } else {
                        std::fs::read_to_string(long(Path::new(&from))).map_err(|e| format!("读不了规则文件：{e}"))?
                    };
                    Some(Rules::parse_toml(&t)?.f)
                };
                let mut lib = Lib::open(&root, true)?;
                if let Some(mut f) = import {
                    // 旧的一级分类里已经有文件的要留着，否则那些文件会变成“未归类”
                    for a in &lib.rules.f.areas {
                        let used = std::fs::read_dir(long(&Path::new(&root).join(a))).is_ok_and(|mut d| d.next().is_some());
                        if used && !f.areas.contains(a) {
                            f.areas.push(a.clone());
                        }
                    }
                    save_rules(&lib, &f)?;
                    lib = Lib::open(&root, true)?;
                }
                lib.set = index::Settings { sources, skip };
                lib.save_settings()?;
                app.set_lib(lib)?;
                if let Some(p) = &*app.remember.lock().unwrap() {
                    if let Some(d) = p.parent() {
                        std::fs::create_dir_all(d).map_err(es)?;
                    }
                    fsx::write_atomic(p, json!({ "library": root }).to_string().as_bytes()).map_err(es)?;
                }
            }
            start_scan(app)?;
            Ok(json!({}))
        }
        "/api/demo" => {
            {
                let _g = app.lock()?;
                let lib = demo::create()?;
                *app.remember.lock().unwrap() = None;
                app.set_lib(lib)?;
            }
            start_scan(app)?;
            Ok(json!({}))
        }
        "/api/scan" => start_scan(app).map(|_| json!({})),
        "/api/progress" => Ok(json!(*app.prog.lock().unwrap())),
        "/api/search" => {
            let q: Query = de(b)?;
            let items = app.items.read().unwrap().clone();
            Ok(json!(index::search(&items, &q)))
        }
        "/api/ids" => {
            let q: Query = de(b)?;
            let items = app.items.read().unwrap().clone();
            Ok(json!(index::search_ids(&items, &q)))
        }
        "/api/rules" => {
            let lib = app.lib()?;
            let f = &lib.rules.f;
            Ok(json!({ "areas": f.areas, "topics": f.topics, "subject_label": f.subject_label, "subject_values": f.subject_values,
                "name_only_keywords": f.name_only_keywords, "subject_pattern": f.subject_pattern }))
        }
        "/api/suggest" => {
            let lib = app.lib()?;
            let items = app.items.read().unwrap().clone();
            Ok(json!(suggest::suggest(&lib.rules, &items)))
        }
        "/api/rules_preview" => {
            let lib = app.lib()?;
            let items = app.items.read().unwrap().clone();
            let r = Rules::new(suggest::merge(&lib.rules.f, de(b)?))?;
            Ok(json!(suggest::preview(&r, &items)))
        }
        "/api/rules_save" => {
            {
                let _g = app.lock()?;
                let lib = app.lib()?;
                let f = suggest::merge(&lib.rules.f, de(b)?);
                Rules::new(f.clone())?;
                save_rules(&lib, &f)?;
                app.set_lib(Lib::open(&lib.root, true)?)?;
            }
            // 只登记名称的词可能变了，要重新扫描
            start_scan(app)?;
            Ok(json!({}))
        }
        "/api/drop_start" => {
            #[derive(Deserialize)]
            struct P {
                names: Vec<String>,
            }
            let p: P = de(b)?;
            let lib = app.lib()?;
            if p.names.len() > 50_000 {
                return Err("一次最多拖入 5 万个文件，更多的请在“设置”里加为现有文件夹".into());
            }
            // 先只看名称：不能收的不让网页读取内容
            let why: Vec<Option<String>> = p.names.iter().map(|n| intake::refuse(&lib, n, None)).collect();
            let skipped = p.names.iter().zip(&why).filter_map(|(n, w)| Some((n.clone(), w.clone()?))).collect();
            let accept: Vec<bool> = why.iter().map(|w| w.is_none()).collect();
            let tray = intake::open_tray(&lib)?;
            let mut d = app.drops.lock().unwrap();
            let id = d.iter().map(|x| x.id).max().unwrap_or(0) + 1;
            d.push(Drop1 { id, tray, names: p.names, got: vec![], skipped });
            Ok(json!({ "id": id, "accept": accept }))
        }
        "/api/drop_finish" => {
            #[derive(Deserialize)]
            struct P {
                id: u64,
                /// 网页没能读到的文件和原因
                failed: Vec<(String, String)>,
            }
            let p: P = de(b)?;
            let _g = app.lock_wait()?;
            let mut d = {
                let mut all = app.drops.lock().unwrap();
                let n = all.iter().position(|d| d.id == p.id).ok_or("这次拖入已经结束")?;
                all.remove(n)
            };
            d.skipped.extend(p.failed);
            let got: Vec<(String, String)> = d.got.iter().map(|&n| (d.names[n].clone(), String::new())).collect();
            let mut o = intake::finish(&*app.lib()?, &d.tray, &got, d.skipped)?;
            o.warn = app.refresh(true)?.unwrap_or_default();
            Ok(json!(o))
        }
        // 又双击了一次程序，或者把文件拖到了程序图标上
        "/api/show" => {
            #[derive(Deserialize)]
            struct P {
                paths: Vec<String>,
            }
            let p: P = de(b)?;
            let r = if p.paths.is_empty() { Ok(()) } else { take_paths(app, p.paths) };
            let window = app.tell(Note::Show);
            r.map(|_| json!({ "window": window }))
        }
        "/api/quit" => {
            let _b = app.lock()?;
            if !app.tell(Note::Quit) {
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    std::process::exit(0);
                });
            }
            Ok(json!({}))
        }
        "/api/drop_paths" => {
            #[derive(Deserialize)]
            struct P {
                paths: Vec<String>,
            }
            let p: P = de(b)?;
            take_paths(app, p.paths).map(|_| json!({}))
        }
        "/api/dropped" => Ok(json!(app.dropped.lock().unwrap().pop_front())),
        "/api/meta" => meta(app, b),
        "/api/plan" => {
            #[derive(Deserialize)]
            struct P {
                ids: Vec<i64>,
            }
            let p: P = de(b)?;
            Ok(json!(archive::plan(&*app.lib()?, &app.items.read().unwrap().clone(), &p.ids)))
        }
        "/api/apply" => {
            #[derive(Deserialize)]
            struct P {
                list: Vec<archive::Do>,
                #[serde(default)]
                batch: i64,
                /// 后面还有同一批的，先不刷新 CSV
                #[serde(default)]
                more: bool,
            }
            let p: P = de(b)?;
            let _g = app.lock()?;
            let items = app.items.read().unwrap().clone();
            let (batch, done) = archive::apply(&*app.lib()?, &items, &p.list, p.batch)?;
            let warn = app.refresh(!p.more)?;
            Ok(json!({ "batch": batch, "done": done, "warn": warn }))
        }
        "/api/batches" => Ok(json!(archive::batches(&app.lib()?.connect()?)?)),
        "/api/undo" => {
            #[derive(Deserialize)]
            struct P {
                batch: i64,
            }
            let p: P = de(b)?;
            let _g = app.lock()?;
            let done = archive::undo(&*app.lib()?, p.batch)?;
            let warn = app.refresh(true)?;
            Ok(json!({ "done": done, "warn": warn }))
        }
        "/api/project" => {
            #[derive(Deserialize)]
            struct P {
                name: String,
            }
            let p: P = de(b)?;
            Ok(json!({ "path": archive::new_project(&*app.lib()?, &p.name)? }))
        }
        "/api/export" => {
            let lib = app.lib()?;
            let n = lib.export(&app.items.read().unwrap().clone())?;
            Ok(json!({ "count": n, "dir": plain(&lib.index_dir()) }))
        }
        "/api/open" => {
            #[derive(Deserialize)]
            struct P {
                #[serde(default)]
                id: i64,
                #[serde(default)]
                reveal: bool,
                /// 打开程序自己的位置：index 索引文件夹，rules 规则文件
                #[serde(default)]
                what: String,
            }
            let p: P = de(b)?;
            let lib = app.lib()?;
            match p.what.as_str() {
                "index" => open(&lib.index_dir(), false),
                "rules" => open(&lib.rules_path(), false),
                _ => {
                    let items = app.items.read().unwrap().clone();
                    let i = items.iter().find(|i| i.id == p.id).ok_or("找不到这个文件")?;
                    let path = fsx::join_rel(lib.root_path(&i.root), &i.rel);
                    if !fsx::exists(&path) {
                        return Err("文件已经不在这里，请重新扫描".into());
                    }
                    // 会直接运行的文件只定位，不打开
                    let run = ["exe", "com", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "msi", "scr", "lnk", "url", "reg", "hta", "pif", "jar"];
                    open(&path, p.reveal || run.contains(&i.ext.as_str()))
                }
            }?;
            Ok(json!({}))
        }
        _ => Err("没有这个功能".into()),
    }
}

/// 覆盖规则文件前先留一份备份。
fn save_rules(lib: &Lib, f: &crate::rules::RulesFile) -> Res<()> {
    let p = lib.rules_path();
    if fsx::exists(&p) {
        let b = p.with_file_name(format!("规则-备份-{}.toml", chrono::Local::now().format("%Y%m%d-%H%M%S%3f")));
        std::fs::copy(long(&p), long(&b)).map_err(es)?;
    }
    let t = format!("\u{feff}{}", f.render().replace('\n', "\r\n"));
    fsx::write_atomic(&p, t.as_bytes()).map_err(es)
}

fn state(app: &App) -> Res<Value> {
    let Some(lib) = app.lib.read().unwrap().clone() else {
        return Ok(json!({ "setup": true }));
    };
    let items = app.items.read().unwrap().clone();
    let flag = |f: &str| items.iter().filter(|i| !i.sens && i.flags.iter().any(|x| x == f)).count();
    let mut groups = std::collections::HashMap::<i64, i64>::new();
    let mut waste = 0;
    for i in items.iter().filter(|i| i.dup > 0) {
        if groups.insert(i.dup, i.size).is_some() {
            waste += i.size;
        }
    }
    let r = &lib.rules.f;
    Ok(json!({
        "setup": false, "root": lib.root, "sources": lib.set.sources, "skip": lib.set.skip,
        "demo": app.remember.lock().unwrap().is_none() && demo::is_demo(&lib.root),
        "last_scan": index::last_scan(&lib.connect()?),
        "areas": r.areas, "topics": r.topics.iter().map(|t| [&t.area, &t.topic]).collect::<Vec<_>>(),
        "keywords": r.name_only_keywords,
        "total": items.len(), "sens": items.iter().filter(|i| i.sens).count(),
        "in_lib": items.iter().filter(|i| i.root == LIB).count(),
        "inbox": items.iter().filter(|i| i.inbox).count(),
        "dup_groups": groups.len(), "dup_waste": waste,
        "bad": flag("命名不合规"), "subject_label": r.subject_label, "subject_none": r.subject_none, "norule": flag("没有对应规则"), "conflict": flag(&format!("{}不一致", r.subject_label)), "undated": flag("没有时间"),
    }))
}

fn meta(app: &App, b: &str) -> Res<Value> {
    #[derive(Deserialize)]
    struct M {
        ids: Vec<i64>,
        people: Option<String>,
        breed: Option<String>,
        status: Option<String>,
        note: Option<String>,
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
        sens: Option<bool>,
    }
    let m: M = de(b)?;
    let _g = app.lock()?;
    let mut c = app.lib()?.connect()?;
    let tx = c.transaction().map_err(es)?;
    let tag = |t: &String| t.replace([';', '；'], " ").trim().to_string();
    for id in &m.ids {
        for (col, v) in [("people", &m.people), ("breed", &m.breed), ("status", &m.status), ("note", &m.note)] {
            if let Some(v) = v {
                tx.execute(&format!("UPDATE files SET {col}=?2 WHERE id=?1"), params![id, v.trim()]).map_err(es)?;
            }
        }
        for t in m.add.iter().map(tag).filter(|t| !t.is_empty()) {
            tx.execute("INSERT OR IGNORE INTO tags SELECT id, ?2 FROM files WHERE id=?1", params![id, t]).map_err(es)?;
        }
        for t in m.remove.iter().map(tag) {
            tx.execute("DELETE FROM tags WHERE file_id=?1 AND tag=?2", params![id, t]).map_err(es)?;
        }
        if let Some(s) = m.sens {
            tx.execute("UPDATE files SET sens=?2, sens_manual=?2, qhash=CASE ?2 WHEN 1 THEN NULL ELSE qhash END, hash=CASE ?2 WHEN 1 THEN NULL ELSE hash END WHERE id=?1", params![id, s]).map_err(es)?;
        }
    }
    tx.commit().map_err(es)?;
    drop(c);
    Ok(json!({ "warn": app.refresh(true)? }))
}

#[cfg(windows)]
fn open(p: &Path, reveal: bool) -> Res<()> {
    use std::os::windows::process::CommandExt;
    let s = p.to_string_lossy().replace('/', "\\"); // Windows 路径里不会有双引号
    let mut c = std::process::Command::new("explorer.exe");
    if reveal { c.raw_arg(format!("/select,\"{s}\"")) } else { c.raw_arg(format!("\"{s}\"")) };
    c.spawn().map(|_| ()).map_err(|e| format!("打不开：{e}"))
}
#[cfg(not(windows))]
fn open(p: &Path, reveal: bool) -> Res<()> {
    let p = if reveal { p.parent().unwrap_or(p) } else { p };
    std::process::Command::new("xdg-open").arg(p).spawn().map(|_| ()).map_err(|e| format!("打不开：{e}"))
}
