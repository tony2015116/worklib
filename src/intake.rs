//! 拖入文件：复制到收件箱，再按规则自动命名和归档。原文件始终不动。
use crate::archive::{self, Do, check_segment};
use crate::fsx::{self, join_rel, long, plain};
use crate::index::{self, Item, LIB, Lib, Res, es};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const PREFIX: &str = "拖入-";

#[derive(Serialize, Clone, Default)]
pub struct Outcome {
    pub batch: i64,
    /// (原名称, 新位置)
    pub moved: Vec<(String, String)>,
    /// 留在收件箱等用户确认的文件编号
    pub pending: Vec<i64>,
    /// (原名称, 总文件夹里已有的位置)
    pub same: Vec<(String, String)>,
    /// (原名称, 没有处理的原因)
    pub skipped: Vec<(String, String)>,
    pub warn: String,
}

/// 只看名称和路径决定能不能收。返回原因表示不收，此时不会读取内容。
pub fn refuse(lib: &Lib, rel: &str, full: Option<&str>) -> Option<String> {
    let r = &lib.rules.f;
    let segs: Vec<&str> = rel.split('/').collect();
    let (name, dirs) = segs.split_last()?;
    for s in &segs {
        if let Err(e) = check_segment(s) {
            return Some(e);
        }
    }
    if dirs.iter().any(|d| r.ignore_dirs.iter().any(|x| x.eq_ignore_ascii_case(d))) || r.ignore_file_prefix.iter().any(|p| name.starts_with(p.as_str())) {
        return Some("系统或临时文件".into());
    }
    let full = full.unwrap_or(rel);
    if lib.is_skipped(full, full) {
        return Some("在“完全跳过”的文件夹里".into());
    }
    if lib.rules.name_only(&full.replace('\\', "/"), false) {
        return Some("只登记名称、不读内容的文件，请手动处理".into());
    }
    None
}

/// 在收件箱里新建一个只属于这次拖入的文件夹，返回相对路径。
pub fn open_tray(lib: &Lib) -> Res<String> {
    let inbox = join_rel(&lib.root, &lib.rules.f.inbox);
    fs::create_dir_all(long(&inbox)).map_err(es)?;
    for n in 1..100_000 {
        let d = format!("{PREFIX}{n}");
        match fs::create_dir(long(&inbox.join(&d))) {
            Ok(()) => return Ok(format!("{}/{d}", lib.rules.f.inbox)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("不能写入收件箱：{e}")),
        }
    }
    Err("收件箱里没处理的文件太多了".into())
}

/// 把内容写进收件箱。先写临时名，写完整了再改成正式名称。
pub fn put(lib: &Lib, tray: &str, rel: &str, from: &mut dyn Read, size: u64, mtime_ms: i64) -> Res<()> {
    let dst = join_rel(&lib.root, &format!("{tray}/{rel}"));
    let dir = dst.parent().ok_or("位置有误")?;
    fs::create_dir_all(long(dir)).map_err(es)?;
    if fsx::exists(&dst) {
        return Err("同一次拖入里有同名文件".into());
    }
    let tmp = dir.join(format!(".~{}", rel.rsplit('/').next().unwrap_or("")));
    let mut run = || -> Res<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(long(&tmp)).map_err(es)?;
        let n = std::io::copy(from, &mut f).map_err(es)?;
        if n != size {
            return Err("文件没有传完整".into());
        }
        if mtime_ms > 0 {
            let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(mtime_ms as u64));
        }
        drop(f);
        fs::rename(long(&tmp), long(&dst)).map_err(es)
    };
    run().inspect_err(|_| {
        let _ = fs::remove_file(long(&tmp)); // 本程序刚写的临时文件
    })
}

/// 从本机路径收文件（拖到程序图标上时用）。返回收下的 (相对路径, 完整原路径) 和没收的。
pub fn copy_paths(lib: &Lib, tray: &str, paths: &[String]) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let (mut ok, mut no) = (vec![], vec![]);
    for p in paths {
        let root = PathBuf::from(p);
        let base = root.parent().map(|x| x.to_path_buf()).unwrap_or_default();
        let r = &lib.rules.f;
        if fsx::is_within(p, &lib.root) || fsx::is_within(&lib.root, p) {
            no.push((p.clone(), "已经在总文件夹里，或者包含总文件夹".into()));
            continue;
        }
        let walk = walkdir::WalkDir::new(long(&root)).follow_links(false).into_iter().filter_entry(|e| {
            !e.file_type().is_dir() || !r.ignore_dirs.iter().any(|d| d.eq_ignore_ascii_case(&e.file_name().to_string_lossy()))
        });
        for e in walk {
            let e = match e {
                Ok(e) => e,
                Err(x) => {
                    no.push((x.path().map(plain).unwrap_or(p.clone()), "读不到".into()));
                    continue;
                }
            };
            if !e.file_type().is_file() {
                continue;
            }
            let full = plain(e.path());
            let rel = Path::new(&full).strip_prefix(&base).map(|x| x.to_path_buf()).unwrap_or(e.file_name().into());
            let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/");
            if let Some(why) = refuse(lib, &rel, Some(&full)) {
                no.push((full, why));
                continue;
            }
            let run = || -> Res<()> {
                let m = fs::metadata(e.path()).map_err(es)?;
                if fsx::is_cloud_only(&m) {
                    return Err("还没下载到本机".into());
                }
                let mut f = File::open(e.path()).map_err(|e| format!("打不开：{e}"))?;
                put(lib, tray, &rel, &mut f, m.len(), fsx::mtime_ms(&m))
            };
            match run() {
                Ok(()) => ok.push((rel, full)),
                Err(w) => no.push((full, w)),
            }
        }
    }
    (ok, no)
}

/// 收完之后：登记、判断、归档。
/// 规则对得上、没有疑问的自动归档；其余留在收件箱等用户确认。
pub fn finish(lib: &Lib, tray: &str, got: &[(String, String)], mut skipped: Vec<(String, String)>) -> Res<Outcome> {
    let rels: Vec<(String, String)> = got.iter().map(|(r, o)| (format!("{tray}/{r}"), o.clone())).collect();
    let bad = index::add_files(lib, &rels)?;
    skipped.extend(bad.into_iter().map(|(r, e)| (r.trim_start_matches(tray).trim_start_matches('/').to_string(), e)));
    let items = lib.load_items()?;
    let mine: HashSet<&str> = rels.iter().map(|x| x.0.as_str()).collect();
    let new: Vec<&Item> = items.iter().filter(|i| i.root == LIB && mine.contains(i.rel.as_str())).collect();
    let by: HashMap<i64, &Item> = new.iter().map(|i| (i.id, *i)).collect();
    let kept: HashMap<&str, &Item> =
        items.iter().filter(|i| i.root == LIB && !i.inbox && i.size > 0).filter_map(|i| Some((i.hash.as_deref()?, i))).collect();
    let mut out = Outcome { skipped, ..Default::default() };

    // 总文件夹里已有相同内容：不存第二份，去掉刚复制进收件箱的这份（原文件还在原处）
    let mut ids = vec![];
    for i in &new {
        let same = i.hash.as_deref().and_then(|h| kept.get(h));
        match same {
            Some(k) if same_now(lib, i, k) => {
                let p = join_rel(&lib.root, &i.rel);
                fs::remove_file(long(&p)).map_err(es)?;
                lib.connect()?.execute("DELETE FROM files WHERE id=?1", [i.id]).map_err(es)?;
                out.same.push((i.name.clone(), k.rel.clone()));
            }
            _ => ids.push(i.id),
        }
    }
    let plans = archive::plan(lib, &items, &ids);
    let sure = |p: &archive::Plan| p.ok && by.get(&p.id).is_some_and(|i| i.basis == "rule");
    let list: Vec<Do> = plans.iter().filter(|p| sure(p)).map(|p| Do { id: p.id, dir: p.dir.clone(), name: p.name.clone() }).collect();
    out.pending = plans.iter().filter(|p| !sure(p)).map(|p| p.id).collect();
    if !list.is_empty() {
        let (batch, done) = archive::apply(lib, &items, &list, 0)?;
        out.batch = batch;
        for (d, r) in list.iter().zip(done) {
            if r.ok {
                out.moved.push((by[&d.id].name.clone(), format!("{}/{}", d.dir, d.name)));
            } else {
                out.pending.push(d.id);
            }
        }
    }
    drop_empty(&join_rel(&lib.root, tray));
    Ok(out)
}

/// 删除副本前再核对一次两份内容确实相同。
fn same_now(lib: &Lib, a: &Item, b: &Item) -> bool {
    let h = |i: &Item| fsx::full_hash(&join_rel(&lib.root, &i.rel)).ok();
    a.size == b.size && h(a).is_some() && h(a) == h(b)
}

/// 只会删掉空文件夹。
fn drop_empty(dir: &Path) {
    if let Ok(rd) = fs::read_dir(long(dir)) {
        for e in rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            drop_empty(&e.path());
        }
    }
    let _ = fs::remove_dir(long(dir));
}
