//! 索引：SQLite 存储、扫描、筛选、导出。
use crate::fsx::{self, join_rel, long, plain};
use crate::rules::{self, INDEX_DIR, Parsed, Rules};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub type Res<T> = Result<T, String>;
pub fn es<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// 数据库里用它代表总文件夹，这样整个总文件夹换位置后索引仍有效。
pub const LIB: &str = "";
pub const CSV: &str = "文件索引.csv";

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Settings {
    /// 只读扫描的现有文件夹
    pub sources: Vec<String>,
    /// 完全跳过的文件夹：完整路径，或单独的文件夹名
    pub skip: Vec<String>,
}

pub struct Lib {
    pub root: String,
    pub set: Settings,
    pub rules: Rules,
}

#[derive(Serialize, Clone, Default)]
pub struct Item {
    pub id: i64,
    /// 所在根文件夹；空串代表总文件夹
    pub root: String,
    pub rel: String,
    pub path: String,
    pub name: String,
    pub ext: String,
    pub kind: String,
    pub size: i64,
    pub mtime: i64,
    pub area: String,
    pub topic: String,
    pub time: String,
    pub year: String,
    pub subject: String,
    pub content: String,
    pub version: String,
    pub form_no: String,
    /// 业务、主题是推测的（文件还没放进总文件夹）
    pub guess: bool,
    pub basis: String,
    pub people: String,
    pub breed: String,
    pub status: String,
    pub note: String,
    /// 拖入或归档之前的位置
    pub origin: String,
    pub tags: Vec<String>,
    pub sens: bool,
    pub cloud: bool,
    pub archived: bool,
    pub inbox: bool,
    /// 内容相同的文件共用一个编号，0 表示没有重复
    pub dup: i64,
    pub flags: Vec<String>,
    #[serde(skip)]
    pub hash: Option<String>,
}

impl Lib {
    pub fn index_dir(&self) -> PathBuf {
        Path::new(&self.root).join(INDEX_DIR)
    }
    pub fn rules_path(&self) -> PathBuf {
        self.index_dir().join("规则.toml")
    }
    pub fn root_path<'a>(&'a self, root: &'a str) -> &'a str {
        if root == LIB { &self.root } else { root }
    }

    /// 打开总文件夹；create 为真时补齐缺少的文件夹和规则文件，已有内容一律不动。
    pub fn open(root: &str, create: bool) -> Res<Lib> {
        let rootp = PathBuf::from(root);
        if !rootp.is_absolute() {
            return Err("请填写完整路径，例如 D:\\工作资料".into());
        }
        let idx = rootp.join(INDEX_DIR);
        if create {
            std::fs::create_dir_all(long(&idx)).map_err(|e| format!("不能创建文件夹：{e}"))?;
        } else if !long(&idx).is_dir() {
            return Err(format!("找不到总文件夹：{root}"));
        }
        let rp = idx.join("规则.toml");
        if !fsx::exists(&rp) {
            // 记事本能正确识别带 BOM 的 UTF-8；换行用 CRLF
            let t = format!("\u{feff}{}", rules::DEFAULT.replace("\r\n", "\n").replace('\n', "\r\n"));
            fsx::write_atomic(&rp, t.as_bytes()).map_err(es)?;
        }
        let rules = Rules::parse_toml(&std::fs::read_to_string(long(&rp)).map_err(es)?)?;
        if create {
            for d in rules.f.areas.iter().chain([&rules.f.inbox, &rules.f.archive_dir]) {
                std::fs::create_dir_all(long(&rootp.join(d))).map_err(es)?;
            }
        }
        let set = match std::fs::read_to_string(long(&idx.join("设置.json"))) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| format!("设置.json 有误：{e}"))?,
            Err(_) => Settings::default(),
        };
        let lib = Lib { root: root.to_string(), set, rules };
        lib.connect()?;
        Ok(lib)
    }

    pub fn save_settings(&self) -> Res<()> {
        let t = serde_json::to_string_pretty(&self.set).map_err(es)?;
        fsx::write_atomic(&self.index_dir().join("设置.json"), t.as_bytes()).map_err(es)
    }

    pub fn connect(&self) -> Res<Connection> {
        let c = Connection::open(long(&self.index_dir().join("index.db"))).map_err(|e| format!("打不开索引：{e}"))?;
        c.busy_timeout(std::time::Duration::from_secs(10)).map_err(es)?;
        c.execute_batch(
            "PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS files(
               id INTEGER PRIMARY KEY, root TEXT NOT NULL, rel TEXT NOT NULL,
               size INTEGER NOT NULL, mtime INTEGER NOT NULL,
               qhash TEXT, hash TEXT,
               sens INTEGER NOT NULL DEFAULT 0, sens_manual INTEGER,
               cloud INTEGER NOT NULL DEFAULT 0, missing INTEGER NOT NULL DEFAULT 0,
               keep_name INTEGER NOT NULL DEFAULT 0, origin TEXT NOT NULL DEFAULT '',
               people TEXT NOT NULL DEFAULT '', breed TEXT NOT NULL DEFAULT '',
               status TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '',
               UNIQUE(root, rel));
             CREATE TABLE IF NOT EXISTS tags(
               file_id INTEGER NOT NULL, tag TEXT NOT NULL, PRIMARY KEY(file_id, tag)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS ops(
               id INTEGER PRIMARY KEY, batch INTEGER NOT NULL, at TEXT NOT NULL,
               kind TEXT NOT NULL, src_id INTEGER, dst_id INTEGER,
               src TEXT NOT NULL, src_rel TEXT NOT NULL, dst_rel TEXT NOT NULL,
               hash TEXT, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
               new_dirs TEXT NOT NULL DEFAULT '[]', undone INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);",
        )
        .map_err(es)?;
        Ok(c)
    }

    /// full 是完整路径，rel 是相对所在根文件夹的路径（只写文件夹名的规则不看根文件夹以上的部分）。
    pub fn is_skipped(&self, full: &str, rel: &str) -> bool {
        self.set.skip.iter().any(|s| {
            if s.contains('/') || s.contains('\\') {
                fsx::is_within(full, s)
            } else {
                fsx::key(rel).split('/').any(|seg| seg == fsx::key(s))
            }
        })
    }

    pub fn load_items(&self) -> Res<Vec<Item>> {
        let c = self.connect()?;
        let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
        let mut st = c.prepare("SELECT file_id, tag FROM tags ORDER BY tag").map_err(es)?;
        for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(es)? {
            let (i, t) = r.map_err(es)?;
            tags.entry(i).or_default().push(t);
        }
        let mut st = c
            .prepare(
                "SELECT src_id FROM ops JOIN files f ON f.id=dst_id AND f.missing=0
                 WHERE kind='copy' AND undone=0 AND src_id IS NOT NULL",
            )
            .map_err(es)?;
        let archived: HashSet<i64> =
            st.query_map([], |r| r.get(0)).map_err(es)?.collect::<Result<_, _>>().map_err(es)?;
        let mut st = c
            .prepare(
                "SELECT id,root,rel,size,mtime,hash,sens,cloud,people,breed,status,note,keep_name,origin
                 FROM files WHERE missing=0 ORDER BY root, rel",
            )
            .map_err(es)?;
        let mut items: Vec<Item> = st
            .query_map([], |r| {
                let (root, rel): (String, String) = (r.get(1)?, r.get(2)?);
                let keep: bool = r.get(12)?;
                Ok((
                    Item {
                        id: r.get(0)?,
                        size: r.get(3)?,
                        mtime: r.get(4)?,
                        hash: r.get(5)?,
                        sens: r.get(6)?,
                        cloud: r.get(7)?,
                        people: r.get(8)?,
                        breed: r.get(9)?,
                        status: r.get(10)?,
                        note: r.get(11)?,
                        origin: r.get(13)?,
                        root,
                        rel,
                        ..Default::default()
                    },
                    keep,
                ))
            })
            .map_err(es)?
            .map(|x| x.map(|(i, keep)| self.derive(i, keep, &mut tags, &archived)))
            .collect::<Result<_, _>>()
            .map_err(es)?;

        // 内容已经在总文件夹里的原文件，不管是归档来的还是拖入的，都算已归档
        let kept: HashSet<String> = items.iter().filter(|i| i.root == LIB && !i.inbox && i.size > 0).filter_map(|i| i.hash.clone()).collect();
        for i in items.iter_mut().filter(|i| i.root != LIB && i.size > 0) {
            i.archived |= i.hash.as_ref().is_some_and(|h| kept.contains(h));
        }
        // 代码项目、网页存档等成套文件夹，里面的文件不宜单独改名
        let mut sets: HashSet<(String, String)> = HashSet::new();
        for i in &items {
            let (dir, name) = i.rel.rsplit_once('/').unwrap_or(("", &i.rel));
            let low = name.to_lowercase();
            if ["package.json", "cargo.toml", "requirements.txt", "setup.py", "pyproject.toml", "makefile", "cmakelists.txt", "pom.xml"].contains(&low.as_str())
                || ["rproj", "sln", "gradle"].contains(&i.ext.as_str())
            {
                if !dir.is_empty() {
                    sets.insert((i.root.clone(), dir.to_string()));
                }
            }
            if ["html", "htm"].contains(&i.ext.as_str()) {
                sets.insert((i.root.clone(), format!("{}_files", i.rel.trim_end_matches(&name[rules::split_ext(name).0.len()..]))));
            }
        }
        for i in items.iter_mut().filter(|i| i.root != LIB || i.inbox) {
            let hit = i.rel.match_indices('/').any(|(n, _)| sets.contains(&(i.root.clone(), i.rel[..n].to_string())));
            if hit {
                i.flags.push("成套文件夹".into());
            }
        }

        // 已归档的原文件和总文件夹里的副本内容相同是正常的，不算重复
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (n, i) in items.iter().enumerate() {
            if let (Some(h), false, true) = (&i.hash, i.archived, i.size > 0) {
                groups.entry(h.clone()).or_default().push(n);
            }
        }
        for (g, v) in groups.into_values().filter(|v| v.len() > 1).enumerate() {
            for n in v {
                items[n].dup = g as i64 + 1;
                items[n].flags.push("内容重复".into());
            }
        }
        Ok(items)
    }

    fn derive(&self, mut i: Item, keep: bool, tags: &mut HashMap<i64, Vec<String>>, archived: &HashSet<i64>) -> Item {
        let r = &self.rules.f;
        let lib = i.root == LIB;
        let p: Parsed = self.rules.parse(&i.rel, lib);
        i.path = plain(&join_rel(self.root_path(&i.root), &i.rel));
        i.name = i.rel.rsplit('/').next().unwrap_or("").to_string();
        i.ext = rules::split_ext(&i.name).1.to_lowercase();
        i.kind = rules::kind(&i.ext).into();
        i.year = p.year();
        let segs: Vec<&str> = i.rel.split('/').collect();
        i.inbox = lib && segs[0] == r.inbox;
        i.guess = !(lib && r.areas.iter().any(|a| a == segs[0]));
        i.archived = archived.contains(&i.id);
        i.tags = tags.remove(&i.id).unwrap_or_default();
        if i.inbox {
            i.flags.push("在收件箱".into());
        }
        let exempt = keep
            || i.kind == "图片"
            || i.ext == "rproj"
            || (segs[0] == r.project_area && segs.len() > 3 && r.project_keep_name.iter().any(|d| d == segs[2]));
        if lib && !i.inbox && !p.canonical && !exempt && segs[0] != r.archive_dir {
            i.flags.push("命名不合规".into());
        }
        if p.subject_conflict {
            i.flags.push(format!("{}不一致", r.subject_label));
        }
        if p.time.is_empty() && !(lib && (exempt || p.canonical)) {
            i.flags.push("没有时间".into());
        }
        if i.guess && p.basis != "rule" {
            i.flags.push("没有对应规则".into());
        }
        if i.cloud {
            i.flags.push("未下载到本机".into());
        }
        Item { basis: p.basis.into(), area: p.area, topic: p.topic, time: p.time, subject: p.subject, content: p.content, version: p.version, form_no: p.form_no, ..i }
    }

    /// 导出给 R 用的索引。敏感文件不导出。
    pub fn export(&self, items: &[Item]) -> Res<usize> {
        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\"").replace(['\r', '\n'], " "));
        let mut out = String::from(
            "\u{feff}id,in_library,archived,path,name,ext,kind,size,mtime,area,topic,time,year,subject,content,version,form_no,people,breed,status,tags,note,dup_group\r\n",
        );
        let mut n = 0;
        for i in items.iter().filter(|i| !i.sens) {
            n += 1;
            let when = chrono::DateTime::from_timestamp_millis(i.mtime)
                .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default();
            let row = [
                i.id.to_string(), (i.root == LIB).then_some("1").unwrap_or("0").into(), if i.archived { "1" } else { "0" }.into(),
                q(&i.path.replace('\\', "/")), q(&i.name), q(&i.ext), q(&i.kind), i.size.to_string(), when,
                q(&i.area), q(&i.topic), q(&i.time), i.year.clone(), q(&i.subject), q(&i.content), q(&i.version),
                q(&i.form_no), q(&i.people), q(&i.breed), q(&i.status), q(&i.tags.join(";")), q(&i.note),
                if i.dup > 0 { i.dup.to_string() } else { String::new() },
            ];
            out.push_str(&row.join(","));
            out.push_str("\r\n");
        }
        let d = self.index_dir();
        fsx::write_atomic(&d.join(CSV), out.as_bytes())
            .map_err(|e| format!("不能写入“{CSV}”，如果正用 Excel 打开着，请先关闭：{e}"))?;
        let r = include_str!("../assets/worklib.R")
            .replace("@DIR@", &r_ascii(&plain(&d).replace('\\', "/")))
            .replace("@CSV@", &r_ascii(CSV));
        fsx::write_atomic(&d.join("worklib.R"), r.as_bytes()).map_err(es)?;
        Ok(n)
    }
}

/// 非 ASCII 字符写成 \uXXXX，R 在任何系统编码下都能读对。
fn r_ascii(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '"' => "\\\"".into(),
            c if c.is_ascii() => c.to_string(),
            c if (c as u32) > 0xffff => format!("\\U{:08x}", c as u32),
            c => format!("\\u{:04x}", c as u32),
        })
        .collect()
}

#[derive(Serialize, Default, Clone)]
pub struct Progress {
    pub running: bool,
    /// 有拖到程序图标上的文件在排队
    pub queued: usize,
    pub stage: String,
    pub seen: usize,
    pub errors: Vec<String>,
    pub done: String,
}

struct Found {
    root: String,
    rel: String,
    size: i64,
    mtime: i64,
    cloud: bool,
}
struct Old {
    id: i64,
    size: i64,
    mtime: i64,
    qhash: Option<String>,
    hash: Option<String>,
    sens_manual: Option<bool>,
    missing: bool,
    cloud: bool,
}

/// 只读扫描。整个过程只写索引，不碰被扫描的文件。
pub fn scan(lib: &Lib, prog: &Mutex<Progress>) -> Res<String> {
    let stage = |s: &str| prog.lock().unwrap().stage = s.into();
    let err = |s: String| {
        let mut p = prog.lock().unwrap();
        if p.errors.len() < 200 {
            p.errors.push(s);
        }
    };
    let mut c = lib.connect()?;
    stage("正在列出文件");
    let mut found: Vec<Found> = vec![];
    let mut unread: Vec<String> = vec![]; // 这次没读到的文件夹，里面的旧记录不能当作已删除
    let rf = &lib.rules.f;
    let mut roots = vec![LIB.to_string()];
    roots.extend(lib.set.sources.iter().cloned());
    for root in &roots {
        let base = lib.root_path(root).to_string();
        let basep = long(Path::new(&base));
        if !basep.is_dir() {
            err(format!("找不到文件夹，保留原有记录：{base}"));
            unread.push(base);
            continue;
        }
        let walk = walkdir::WalkDir::new(&basep).follow_links(false).into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            let name = e.file_name().to_string_lossy();
            if e.file_type().is_dir() {
                let full = plain(e.path());
                !(rf.ignore_dirs.iter().any(|d| d.eq_ignore_ascii_case(&name))
                    || (root == LIB && e.depth() == 1 && name == INDEX_DIR)
                    || (root != LIB && fsx::is_within(&full, &lib.root))
                    || lib.is_skipped(&full, &name))
            } else {
                !rf.ignore_file_prefix.iter().any(|p| name.starts_with(p.as_str()))
            }
        });
        for e in walk {
            let e = match e {
                Ok(e) => e,
                Err(x) => {
                    if let Some(p) = x.path() {
                        unread.push(plain(p));
                        err(format!("读不到：{}", plain(p)));
                    }
                    continue;
                }
            };
            if !e.file_type().is_file() {
                continue;
            }
            let full = plain(e.path());
            let m = match std::fs::symlink_metadata(e.path()) {
                Ok(m) => m,
                Err(_) => {
                    unread.push(full.clone());
                    err(format!("读不到：{full}"));
                    continue;
                }
            };
            let Ok(rel) = e.path().strip_prefix(&basep) else { continue };
            let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
            found.push(Found { root: root.clone(), rel, size: m.len() as i64, mtime: fsx::mtime_ms(&m), cloud: fsx::is_cloud_only(&m) });
            prog.lock().unwrap().seen = found.len();
        }
    }

    // 旧记录
    let mut old: HashMap<(String, String), Old> = HashMap::new();
    {
        let mut st = c.prepare("SELECT id,root,rel,size,mtime,qhash,hash,sens_manual,missing,cloud FROM files").map_err(es)?;
        let rows = st
            .query_map([], |r| {
                Ok(((r.get(1)?, r.get(2)?), Old { id: r.get(0)?, size: r.get(3)?, mtime: r.get(4)?, qhash: r.get(5)?, hash: r.get(6)?, sens_manual: r.get(7)?, missing: r.get(8)?, cloud: r.get(9)? }))
            })
            .map_err(es)?;
        for r in rows {
            let (k, v) = r.map_err(es)?;
            old.insert(k, v);
        }
    }

    // 指纹：没变的沿用，敏感和未下载的不读
    stage("正在比对文件内容");
    prog.lock().unwrap().seen = 0;
    struct New {
        f: Found,
        id: Option<i64>,
        sens: bool,
        q: Option<String>,
        h: Option<String>,
    }
    let mut news: Vec<New> = Vec::with_capacity(found.len());
    for f in found {
        let o = old.get(&(f.root.clone(), f.rel.clone()));
        let sens = o.and_then(|o| o.sens_manual).unwrap_or_else(|| lib.rules.name_only(&f.rel, f.root == LIB));
        let (mut q, mut h) = (None, None);
        if !sens {
            if let Some(o) = o.filter(|o| o.size == f.size && o.mtime == f.mtime && o.qhash.is_some()) {
                (q, h) = (o.qhash.clone(), o.hash.clone());
            } else if !f.cloud {
                let full = join_rel(lib.root_path(&f.root), &f.rel);
                match fsx::quick_hash(&full, f.size as u64) {
                    Ok((x, whole)) => {
                        h = whole.then(|| x.clone());
                        q = Some(x);
                    }
                    Err(e) => err(format!("打不开：{}（{e}）", plain(&full))),
                }
            }
        }
        news.push(New { id: o.map(|o| o.id), f, sens, q, h });
        prog.lock().unwrap().seen += 1;
    }
    // 指纹相同的才完整比对
    let mut same: HashMap<(i64, String), Vec<usize>> = HashMap::new();
    for (n, x) in news.iter().enumerate() {
        if let Some(q) = &x.q {
            same.entry((x.f.size, q.clone())).or_default().push(n);
        }
    }
    stage("正在确认重复文件");
    for v in same.values().filter(|v| v.len() > 1) {
        for &n in v {
            if news[n].h.is_none() && !news[n].f.cloud {
                let full = join_rel(lib.root_path(&news[n].f.root), &news[n].f.rel);
                match fsx::full_hash(&full) {
                    Ok(h) => news[n].h = Some(h),
                    Err(e) => err(format!("打不开：{}（{e}）", plain(&full))),
                }
            }
        }
    }

    // 不见了的旧记录；按内容认出改名或移动的文件
    stage("正在保存索引");
    let seen: HashSet<i64> = news.iter().filter_map(|x| x.id).collect();
    let mut gone: Vec<(&(String, String), &Old)> = vec![];
    let mut purge: Vec<i64> = vec![];
    for (k, o) in &old {
        if seen.contains(&o.id) {
            continue;
        }
        let full = plain(&join_rel(lib.root_path(&k.0), &k.1));
        if lib.is_skipped(&full, k.1.rsplit_once('/').map_or("", |x| x.0)) || !roots.contains(&k.0) {
            purge.push(o.id); // 设为跳过或移除的来源，连名称也不保留
        } else if !unread.iter().any(|u| fsx::is_within(&full, u)) {
            gone.push((k, o));
        }
    }
    let base = |rel: &str| rel.rsplit('/').next().unwrap_or("").to_string();
    // 普通文件按内容认；只登记名称的文件按“名称+大小+修改时间”认
    let sig = |root: &str, rel: &str, size: i64, mtime: i64, q: &Option<String>| match q {
        Some(q) if size > 0 => format!("{root}|{size}|{q}"),
        _ => format!("{root}|{size}|{mtime}|{}", base(rel)),
    };
    let mut gone_by: HashMap<String, Vec<i64>> = HashMap::new();
    for (k, o) in &gone {
        gone_by.entry(sig(&k.0, &k.1, o.size, o.mtime, &o.qhash)).or_default().push(o.id);
    }
    let mut new_by: HashMap<String, Vec<usize>> = HashMap::new();
    for (n, x) in news.iter().enumerate().filter(|(_, x)| x.id.is_none()) {
        new_by.entry(sig(&x.f.root, &x.f.rel, x.f.size, x.f.mtime, &x.q)).or_default().push(n);
    }
    let mut moved = 0;
    for (s, ns) in &new_by {
        if let (1, Some([id])) = (ns.len(), gone_by.get(s).map(|v| v.as_slice())) {
            news[ns[0]].id = Some(*id);
            moved += 1;
        }
    }

    let tx = c.transaction().map_err(es)?;
    let taken: HashSet<i64> = news.iter().filter_map(|x| x.id).collect();
    for (_, o) in &gone {
        if !taken.contains(&o.id) && !o.missing {
            tx.execute("UPDATE files SET missing=1 WHERE id=?1", [o.id]).map_err(es)?;
        }
    }
    for id in purge {
        tx.execute("DELETE FROM files WHERE id=?1", [id]).map_err(es)?;
        tx.execute("DELETE FROM tags WHERE file_id=?1", [id]).map_err(es)?;
    }
    let mut added = 0;
    for x in &news {
        let f = &x.f;
        match x.id {
            Some(id) => {
                // 扫描期间用户可能手动改了敏感标记，以数据库里的为准
                let unchanged = old.get(&(f.root.clone(), f.rel.clone())).is_some_and(|o| {
                    o.id == id && o.size == f.size && o.mtime == f.mtime && !o.missing && o.cloud == f.cloud
                        && o.qhash == x.q && o.hash == x.h
                });
                if unchanged {
                    tx.execute("UPDATE files SET sens=COALESCE(sens_manual,?2) WHERE id=?1", params![id, x.sens]).map_err(es)?;
                } else {
                    tx.execute(
                        "UPDATE files SET rel=?2,size=?3,mtime=?4,qhash=?5,hash=?6,sens=COALESCE(sens_manual,?7),cloud=?8,missing=0 WHERE id=?1",
                        params![id, f.rel, f.size, f.mtime, x.q, x.h, x.sens, f.cloud],
                    )
                    .map_err(es)?;
                }
            }
            None => {
                added += 1;
                tx.execute(
                    "INSERT INTO files(root,rel,size,mtime,qhash,hash,sens,cloud) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![f.root, f.rel, f.size, f.mtime, x.q, x.h, x.sens, f.cloud],
                )
                .map_err(es)?;
            }
        }
    }
    tx.execute("UPDATE files SET qhash=NULL, hash=NULL WHERE sens=1", []).map_err(es)?;
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    tx.execute("INSERT INTO meta VALUES('last_scan',?1) ON CONFLICT(k) DO UPDATE SET v=?1", [&now]).map_err(es)?;
    tx.commit().map_err(es)?;
    let lost = gone.iter().filter(|(_, o)| !taken.contains(&o.id) && !o.missing).count();
    Ok(format!("共 {} 个文件，新增 {added}，改名或移动 {moved}，不见了 {lost}", news.len()))
}

/// 登记刚放进总文件夹的文件，不用整个重新扫描。rels 是 (相对路径, 原路径)。返回登记不了的。
pub fn add_files(lib: &Lib, rels: &[(String, String)]) -> Res<Vec<(String, String)>> {
    let mut c = lib.connect()?;
    let mut bad = vec![];
    let tx = c.transaction().map_err(es)?;
    for (rel, origin) in rels {
        let p = join_rel(&lib.root, rel);
        let got = std::fs::symlink_metadata(long(&p)).and_then(|m| Ok((fsx::quick_hash(&p, m.len())?, m)));
        let ((q, whole), m) = match got {
            Ok(x) => x,
            Err(e) => {
                bad.push((rel.clone(), format!("登记不了：{e}")));
                continue;
            }
        };
        let size = m.len() as i64;
        let mut hash = whole.then(|| q.clone());
        if !whole {
            // 大文件只有指纹撞上了才完整比对
            let twins: Vec<(i64, String, String, Option<String>)> = {
                let mut st = tx.prepare("SELECT id,root,rel,hash FROM files WHERE size=?1 AND qhash=?2 AND missing=0").map_err(es)?;
                let it = st.query_map(params![size, q], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(es)?;
                it.collect::<Result<_, _>>().map_err(es)?
            };
            if !twins.is_empty() {
                hash = fsx::full_hash(&p).ok();
            }
            for (id, root, r, h) in twins {
                if h.is_none() {
                    if let Ok(h) = fsx::full_hash(&join_rel(lib.root_path(&root), &r)) {
                        tx.execute("UPDATE files SET hash=?2 WHERE id=?1", params![id, h]).map_err(es)?;
                    }
                }
            }
        }
        tx.execute(
            "INSERT INTO files(root,rel,size,mtime,qhash,hash,origin) VALUES('',?1,?2,?3,?4,?5,?6)
             ON CONFLICT(root,rel) DO UPDATE SET size=?2,mtime=?3,qhash=?4,hash=?5,origin=?6,missing=0",
            params![rel, size, fsx::mtime_ms(&m), q, hash, origin],
        )
        .map_err(es)?;
    }
    tx.commit().map_err(es)?;
    Ok(bad)
}

pub fn last_scan(c: &Connection) -> String {
    c.query_row("SELECT v FROM meta WHERE k='last_scan'", [], |r| r.get(0)).optional().ok().flatten().unwrap_or_default()
}

#[derive(Deserialize, Default)]
pub struct Query {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub filters: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub sens: bool,
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub desc: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: usize,
}

pub const DIMS: [&str; 11] = ["place", "area", "topic", "subject", "year", "kind", "status", "people", "breed", "tag", "flag"];

fn dim_values(i: &Item, d: &str) -> Vec<String> {
    let one = |s: &str| vec![s.to_string()];
    let split = |s: &str| {
        let v: Vec<String> = s.split(['、', ',', '，', ';', '；']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        if v.is_empty() { vec![String::new()] } else { v }
    };
    match d {
        "place" => one(if i.root == LIB { "总文件夹" } else if i.archived { "原文件夹（已归档）" } else { "原文件夹（未归档）" }),
        "area" => one(&i.area),
        "topic" => one(&i.topic),
        "subject" => one(&i.subject),
        "year" => one(&i.year),
        "kind" => one(&i.kind),
        "status" => one(&i.status),
        "people" => split(&i.people),
        "breed" => split(&i.breed),
        "tag" => if i.tags.is_empty() { one("") } else { i.tags.clone() },
        "flag" => i.flags.clone(),
        _ => vec![],
    }
}

#[derive(Serialize)]
pub struct Found2<'a> {
    pub total: usize,
    pub bytes: i64,
    pub rows: Vec<&'a Item>,
    pub facets: BTreeMap<&'static str, Vec<(String, usize)>>,
    pub hidden: usize,
}

/// 全部结果的编号，用来一次选中所有结果。
pub fn search_ids(items: &[Item], q: &Query) -> Vec<i64> {
    let q = Query { q: q.q.clone(), filters: q.filters.clone(), sens: q.sens, sort: q.sort.clone(), desc: q.desc, offset: 0, limit: usize::MAX };
    select(items, &q).0.iter().map(|i| i.id).collect()
}

type Facets = BTreeMap<&'static str, HashMap<String, usize>>;
fn select<'a>(items: &'a [Item], q: &Query) -> (Vec<&'a Item>, Facets, usize) {
    let words: Vec<String> = q.q.to_lowercase().split_whitespace().map(String::from).collect();
    let mut facets: Facets = DIMS.iter().map(|d| (*d, HashMap::new())).collect();
    let (mut rows, mut hidden) = (vec![], 0);
    for i in items {
        if !words.is_empty() {
            let hay = format!("{} {} {} {} {} {} {} {} {} {} {}", i.path, i.tags.join(" "), i.note, i.people, i.breed, i.status, i.subject, i.area, i.topic, i.time, i.form_no)
                .to_lowercase();
            if !words.iter().all(|w| hay.contains(w)) {
                continue;
            }
        }
        let mut miss = vec![];
        for d in DIMS {
            if let Some(want) = q.filters.get(d).filter(|w| !w.is_empty()) {
                if !dim_values(i, d).iter().any(|v| want.contains(v)) {
                    miss.push(d);
                }
            }
        }
        if i.sens && !q.sens {
            hidden += miss.is_empty() as usize;
            continue;
        }
        // 每个维度的计数忽略它自己的筛选，方便在同一维度里换选
        for d in DIMS {
            if miss.is_empty() || miss == [d] {
                for v in dim_values(i, d) {
                    *facets.get_mut(d).unwrap().entry(v).or_default() += 1;
                }
            }
        }
        if miss.is_empty() {
            rows.push(i);
        }
    }
    match q.sort.as_str() {
        "name" => rows.sort_by(|a, b| a.name.cmp(&b.name)),
        "size" => rows.sort_by_key(|i| i.size),
        "mtime" => rows.sort_by_key(|i| i.mtime),
        "dup" => rows.sort_by_key(|i| (i.dup, i.rel.clone())),
        _ => rows.sort_by(|a, b| a.time.replace('W', "").cmp(&b.time.replace('W', "")).then(a.name.cmp(&b.name))),
    }
    if q.desc {
        rows.reverse();
    }
    (rows, facets, hidden)
}

pub fn search<'a>(items: &'a [Item], q: &Query) -> Found2<'a> {
    let (rows, facets, hidden) = select(items, q);
    let (total, bytes) = (rows.len(), rows.iter().map(|i| i.size).sum());
    let limit = if q.limit == 0 { 100 } else { q.limit.min(1000) };
    let facets = facets
        .into_iter()
        .map(|(d, m)| {
            let mut v: Vec<_> = m.into_iter().collect();
            if d == "year" {
                v.sort_by(|a, b| b.0.cmp(&a.0));
            } else if d == "area" {
                v.sort();
            } else {
                v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            }
            (d, v)
        })
        .collect();
    Found2 { total, bytes, rows: rows.into_iter().skip(q.offset).take(limit).collect(), facets, hidden }
}
