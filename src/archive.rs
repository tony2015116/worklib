//! 归档：建议名称和位置、执行、撤销，以及新建项目。
use crate::fsx::{self, join_rel, long, plain};
use crate::index::{Item, LIB, Lib, Res, es};
use crate::rules::{self, INDEX_DIR};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

/// Windows 不允许的名称都拒绝，避免写到别处或打不开。
pub fn check_segment(s: &str) -> Res<()> {
    if s.is_empty() || s == "." || s == ".." {
        return Err("名称不能为空".into());
    }
    if s.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) {
        return Err("名称里不能有 \\ / : * ? \" < > |".into());
    }
    if s.starts_with(' ') || s.ends_with([' ', '.']) {
        return Err("名称开头不能是空格，结尾不能是空格或句点".into());
    }
    if s.encode_utf16().count() > 200 {
        return Err("名称太长".into());
    }
    let stem = s.split('.').next().unwrap_or("").trim().to_uppercase();
    let dev = |p: &str| stem.strip_prefix(p).is_some_and(|r| r.len() == 1 && r.chars().all(|c| c.is_ascii_digit()));
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || dev("COM") || dev("LPT") {
        return Err("这个名称被 Windows 保留".into());
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct Plan {
    pub id: i64,
    pub from: String,
    pub kind: &'static str,
    pub dir: String,
    pub name: String,
    /// 可以默认勾选；为假时说明缺信息或有问题
    pub ok: bool,
    pub blocked: bool,
    pub warn: Vec<String>,
    /// 名称各段，供网页批量修改后重新拼接；keep 表示保留原名
    pub time: String,
    pub subject: String,
    pub content: String,
    pub version: String,
    pub ext: String,
    pub mtime: i64,
    pub keep: bool,
}

fn with_ext(stem: &str, ext: &str) -> String {
    if ext.is_empty() { stem.into() } else { format!("{stem}.{ext}") }
}

pub fn plan(lib: &Lib, items: &[Item], ids: &[i64]) -> Vec<Plan> {
    let r = &lib.rules.f;
    let by: HashMap<i64, &Item> = items.iter().map(|i| (i.id, i)).collect();
    let in_lib: HashMap<&str, &Item> =
        items.iter().filter(|i| i.root == LIB && !i.inbox).filter_map(|i| i.hash.as_deref().map(|h| (h, i))).collect();
    // 内容相同的只留一份，优先留名称最短的，这样不会选中“副本”
    let mut best: HashMap<&str, &Item> = HashMap::new();
    for i in ids.iter().filter_map(|id| by.get(id)) {
        if let Some(h) = &i.hash {
            let b = best.entry(h).or_insert(i);
            if (i.name.chars().count(), &i.path) < (b.name.chars().count(), &b.path) {
                *b = i;
            }
        }
    }
    let mut names = HashSet::new();
    ids.iter()
        .filter_map(|id| by.get(id))
        .map(|i| {
            let mut p = Plan {
                id: i.id,
                from: i.path.clone(),
                kind: if i.root == LIB { "move" } else { "copy" },
                dir: String::new(),
                name: i.name.clone(),
                ok: true,
                blocked: false,
                warn: vec![],
                time: i.time.clone(),
                subject: i.subject.clone(),
                content: i.content.clone(),
                version: if i.version.is_empty() { "v01".into() } else { i.version.clone() },
                ext: rules::split_ext(&i.name).1.to_string(),
                mtime: i.mtime,
                keep: true,
            };
            let block = |p: &mut Plan, s: &str| {
                (p.ok, p.blocked) = (false, true);
                p.warn.push(s.into());
            };
            if i.root == LIB && !i.inbox {
                block(&mut p, "已经在总文件夹里，程序不移动它");
                return p;
            }
            if i.sens && i.root != LIB {
                block(&mut p, "只登记名称的文件不读内容，所以不能复制，请手动处理");
                return p;
            }
            if i.cloud {
                block(&mut p, "还没下载到本机，请先在云盘里下载");
                return p;
            }
            let project = i.area == r.project_area;
            if i.area.is_empty() {
                p.ok = false;
                p.warn.push("认不出业务，请填写位置".into());
            } else if project {
                let sub = match i.kind.as_str() {
                    "表格" | "数据" | "压缩包" => 0,
                    "脚本" => 2,
                    "图片" => 3,
                    _ => 4,
                };
                let sub = r.project_subdirs.get(sub).or(r.project_subdirs.last()).cloned().unwrap_or_default();
                p.dir = [i.area.as_str(), &i.topic, &sub].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("/");
                if r.project_keep_name.contains(&sub) {
                    p.warn.push("项目里的数据和脚本保留原名".into());
                }
            } else {
                p.dir = [&i.area, &i.topic, &i.year].iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join("/");
            }
            let keep = i.kind == "图片" || (project && r.project_keep_name.iter().any(|d| p.dir.ends_with(d.as_str())));
            if !keep {
                p.keep = false;
                if i.time.is_empty() {
                    p.ok &= r.time_optional;
                    p.warn.push(if r.time_optional { "没有时间，名称里省略" } else { "找不到时间，请填写" }.into());
                }
                if i.content.is_empty() {
                    // 名称里只有时间、编号时，用主题当内容
                    p.content = if i.topic.is_empty() { "未命名".into() } else { i.topic.clone() };
                    p.warn.push(format!("文件名里没有内容说明，暂写“{}”", p.content));
                }
                if lib.rules.has_subject() && i.subject.is_empty() {
                    p.warn.push(format!("没有{}，暂写“{}”", r.subject_label, r.subject_none));
                }
                p.name = with_ext(&lib.rules.compose(&p.time, &p.subject, &p.content, &p.version), &p.ext);
            }
            match i.basis.as_str() {
                "dir" => p.warn.push("没有对应规则，按原文件夹名归类".into()),
                "kind" => p.warn.push("没有对应规则，按文件类型归类".into()),
                _ => {}
            }
            if i.flags.iter().any(|f| f == "成套文件夹") {
                p.ok = false;
                p.warn.push("属于成套文件夹，单独改名会打乱，建议整个文件夹一起复制".into());
            }
            if i.flags.iter().any(|f| f.ends_with("不一致")) {
                p.ok = false;
                p.warn.push(format!("文件名和文件夹里的{}不一致，请核对", r.subject_label));
            }
            if i.archived && i.hash.as_deref().is_none_or(|h| !in_lib.contains_key(h)) {
                p.ok = false;
                p.warn.push("已经归档过".into());
            }
            if let Some(h) = &i.hash {
                if let Some(x) = in_lib.get(h.as_str()) {
                    p.ok = false;
                    p.warn.push(format!("总文件夹里已有相同内容：{}", x.rel));
                } else if let Some(b) = best.get(h.as_str()).filter(|b| b.id != i.id) {
                    p.ok = false;
                    p.warn.push(format!("和这一批里的“{}”内容相同", b.name));
                }
            }
            if !p.dir.is_empty() {
                let mut taken = |name: &str| {
                    let rel = format!("{}/{}", p.dir, name);
                    fsx::exists(&join_rel(&lib.root, &rel)) || (p.ok && !names.insert(rel.to_lowercase()))
                };
                if taken(&p.name) {
                    // 名称相同但内容不同：往后编版本号；保留原名的加序号
                    let first = p.name.clone();
                    let start = p.version[1..].parse::<u32>().unwrap_or(1);
                    let next = (start + 1..start + 999).find_map(|n| {
                        let v = format!("v{n:02}");
                        let name = if p.keep {
                            with_ext(&format!("{}-{}", rules::split_ext(&first).0, n), &p.ext)
                        } else {
                            with_ext(&lib.rules.compose(&p.time, &p.subject, &p.content, &v), &p.ext)
                        };
                        (!taken(&name)).then_some((name, v))
                    });
                    match next {
                        Some((name, v)) if p.ok => {
                            (p.name, p.version) = (name, v);
                            p.warn.push("和别的文件同名、内容不同，已顺延编号".into());
                        }
                        _ => {
                            p.ok = false;
                            p.warn.push("目标位置已有同名文件".into());
                        }
                    }
                }
            }
            p
        })
        .collect()
}

#[derive(Deserialize)]
pub struct Do {
    pub id: i64,
    pub dir: String,
    pub name: String,
}
#[derive(Serialize)]
pub struct Done {
    pub id: i64,
    pub ok: bool,
    pub msg: String,
}

/// 校验目标位置，返回相对路径。
fn target(lib: &Lib, d: &Do, old_name: &str) -> Res<String> {
    let dir = d.dir.trim().replace('\\', "/");
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        return Err("请填写位置".into());
    }
    let mut segs: Vec<&str> = dir.split('/').collect();
    segs.push(d.name.trim());
    for s in &segs {
        check_segment(s)?;
    }
    if segs[0].eq_ignore_ascii_case(INDEX_DIR) {
        return Err(format!("“{INDEX_DIR}”是程序自己用的"));
    }
    let f = &lib.rules.f;
    if !f.areas.iter().chain([&f.archive_dir]).any(|a| a == segs[0]) {
        return Err(format!("“{}”不是规则里的一级分类", segs[0]));
    }
    let (a, b) = (rules::split_ext(old_name).1, rules::split_ext(d.name.trim()).1);
    if !a.eq_ignore_ascii_case(b) {
        return Err("扩展名不能改".into());
    }
    let rel = segs.join("/");
    // 目标路径上如果有指向别处的链接，就不写
    let mut p = Path::new(&lib.root).to_path_buf();
    for s in &segs[..segs.len() - 1] {
        p.push(s);
        if fs::symlink_metadata(long(&p)).is_ok_and(|m| !m.is_dir()) {
            return Err(format!("“{s}”不是普通文件夹"));
        }
    }
    Ok(rel)
}

fn make_dirs(lib: &Lib, rel: &str) -> Res<Vec<String>> {
    let mut made = vec![];
    let segs: Vec<&str> = rel.split('/').collect();
    for n in 1..segs.len() {
        let d = segs[..n].join("/");
        let p = join_rel(&lib.root, &d);
        if !fsx::exists(&p) {
            fs::create_dir(long(&p)).map_err(|e| format!("不能创建文件夹：{e}"))?;
            made.push(d);
        }
    }
    Ok(made)
}
fn drop_dirs(lib: &Lib, dirs: &[String]) {
    for d in dirs.iter().rev() {
        let _ = fs::remove_dir(long(&join_rel(&lib.root, d))); // 只能删空文件夹
    }
}

/// 复制并核对。目标已存在时失败，绝不覆盖。
fn copy_checked(src: &Path, dst: &Path) -> Res<(String, fs::Metadata)> {
    let mut a = File::open(long(src)).map_err(|e| format!("打不开原文件：{e}"))?;
    let meta = a.metadata().map_err(es)?;
    let mut b = OpenOptions::new().write(true).create_new(true).open(long(dst)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists { "目标位置已有同名文件".to_string() } else { format!("不能写入：{e}") }
    })?;
    let run = || -> Res<String> {
        let mut h = blake3::Hasher::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = a.read(&mut buf).map_err(es)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            b.write_all(&buf[..n]).map_err(es)?;
        }
        if let Ok(t) = meta.modified() {
            let _ = b.set_modified(t);
        }
        b.sync_all().map_err(es)?;
        drop(b);
        let h = h.finalize().to_hex().to_string();
        if fsx::full_hash(dst).map_err(es)? != h {
            return Err("复制后核对不一致".into());
        }
        Ok(h)
    };
    match run() {
        Ok(h) => Ok((h, fs::metadata(long(dst)).map_err(es)?)),
        Err(e) => {
            let _ = fs::remove_file(long(dst)); // 这是刚刚由本程序新建的
            Err(e)
        }
    }
}

/// batch 为 0 时新开一批；分段执行时传入同一批号，撤销时算一批。
pub fn apply(lib: &Lib, items: &[Item], list: &[Do], batch: i64) -> Res<(i64, Vec<Done>)> {
    let mut c = lib.connect()?;
    let by: HashMap<i64, &Item> = items.iter().map(|i| (i.id, i)).collect();
    let last: i64 = c.query_row("SELECT COALESCE(MAX(batch),0) FROM ops", [], |r| r.get(0)).map_err(es)?;
    let batch = if batch > 0 && batch == last { batch } else { last + 1 };
    let done = list
        .iter()
        .map(|d| {
            let r = by.get(&d.id).ok_or("找不到这个文件，请重新扫描".to_string()).and_then(|i| apply_one(lib, &mut c, i, d, batch));
            match r {
                Ok(m) => Done { id: d.id, ok: true, msg: m },
                Err(m) => Done { id: d.id, ok: false, msg: m },
            }
        })
        .collect();
    Ok((batch, done))
}

fn apply_one(lib: &Lib, c: &mut Connection, i: &Item, d: &Do, batch: i64) -> Res<String> {
    let copy = i.root != LIB;
    if !copy && !i.inbox {
        return Err("已经在总文件夹里，程序不移动它".into());
    }
    if copy && i.sens {
        return Err("只登记名称的文件不能复制".into());
    }
    let src = join_rel(lib.root_path(&i.root), &i.rel);
    let m = fs::symlink_metadata(long(&src)).map_err(|_| "原文件不见了，请重新扫描".to_string())?;
    if !m.is_file() || m.len() as i64 != i.size || fsx::mtime_ms(&m) != i.mtime {
        return Err("原文件在扫描后改过，请重新扫描".into());
    }
    if fsx::is_cloud_only(&m) {
        return Err("还没下载到本机".into());
    }
    let rel = target(lib, d, &i.name)?;
    let dst = join_rel(&lib.root, &rel);
    if fsx::exists(&dst) {
        return Err("目标位置已有同名文件".into());
    }
    let dirs = make_dirs(lib, &rel)?;
    let fail = |e: String| {
        drop_dirs(lib, &dirs);
        e
    };
    let keep = i.name == d.name.trim();
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let dj = serde_json::to_string(&dirs).map_err(es)?;
    if copy {
        let (h, dm) = copy_checked(&src, &dst).map_err(fail)?;
        let res = (|| -> rusqlite::Result<()> {
            let tx = c.transaction()?;
            // 同一位置以前有过、现在不见了的旧记录让位
            tx.execute("DELETE FROM tags WHERE file_id IN (SELECT id FROM files WHERE root='' AND rel=?1)", [&rel])?;
            tx.execute("DELETE FROM files WHERE root='' AND rel=?1", [&rel])?;
            tx.execute(
                "INSERT INTO files(root,rel,size,mtime,qhash,hash,keep_name,origin,people,breed,status,note)
                 SELECT '',?2,?3,?4,qhash,?5,?6,?7,people,breed,status,note FROM files WHERE id=?1",
                params![i.id, rel, dm.len() as i64, fsx::mtime_ms(&dm), h, keep, i.path],
            )?;
            let new = tx.last_insert_rowid();
            tx.execute("INSERT INTO tags SELECT ?1, tag FROM tags WHERE file_id=?2", [new, i.id])?;
            tx.execute(
                "INSERT INTO ops(batch,at,kind,src_id,dst_id,src,src_rel,dst_rel,hash,size,mtime,new_dirs) VALUES(?1,?2,'copy',?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![batch, now, i.id, new, i.path, i.rel, rel, h, dm.len() as i64, fsx::mtime_ms(&dm), dj],
            )?;
            tx.commit()
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(long(&dst));
            return Err(fail(format!("不能记录操作，已取消：{e}")));
        }
        Ok("已复制并核对".into())
    } else {
        fs::rename(long(&src), long(&dst)).map_err(|e| fail(format!("不能移动，文件可能正被打开：{e}")))?;
        let res = (|| -> rusqlite::Result<()> {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM tags WHERE file_id IN (SELECT id FROM files WHERE root='' AND rel=?1 AND id<>?2)", params![rel, i.id])?;
            tx.execute("DELETE FROM files WHERE root='' AND rel=?1 AND id<>?2", params![rel, i.id])?;
            tx.execute(
                "UPDATE files SET rel=?2, keep_name=?3, origin=CASE origin WHEN '' THEN ?4 ELSE origin END,
                 sens_manual=CASE sens WHEN 1 THEN 1 ELSE sens_manual END WHERE id=?1",
                params![i.id, rel, keep, i.path],
            )?;
            tx.execute(
                "INSERT INTO ops(batch,at,kind,src_id,dst_id,src,src_rel,dst_rel,hash,size,mtime,new_dirs) VALUES(?1,?2,'move',?3,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![batch, now, i.id, i.path, i.rel, rel, i.hash, i.size, i.mtime, dj],
            )?;
            tx.commit()
        })();
        if let Err(e) = res {
            let _ = fs::rename(long(&dst), long(&src));
            return Err(fail(format!("不能记录操作，已取消：{e}")));
        }
        Ok("已移动".into())
    }
}

#[derive(Serialize)]
pub struct Batch {
    pub batch: i64,
    pub at: String,
    pub total: i64,
    pub undone: i64,
    pub list: Vec<(String, String, bool)>,
}

pub fn batches(c: &Connection) -> Res<Vec<Batch>> {
    let mut st = c.prepare("SELECT batch,at,src,dst_rel,undone FROM ops ORDER BY batch DESC, id").map_err(es)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, bool>(4)?)))
        .map_err(es)?;
    let mut v: Vec<Batch> = vec![];
    for r in rows {
        let (batch, at, src, dst, undone) = r.map_err(es)?;
        if v.last().is_none_or(|b| b.batch != batch) {
            v.push(Batch { batch, at, total: 0, undone: 0, list: vec![] });
        }
        let b = v.last_mut().unwrap();
        b.total += 1;
        b.undone += undone as i64;
        b.list.push((src, dst, undone));
    }
    Ok(v)
}

pub fn undo(lib: &Lib, batch: i64) -> Res<Vec<Done>> {
    let mut c = lib.connect()?;
    type Row = (i64, String, i64, i64, String, String, Option<String>, i64, i64, String, String);
    let rows: Vec<Row> = {
        let mut st = c
            .prepare(
                "SELECT id,kind,COALESCE(src_id,0),COALESCE(dst_id,0),src_rel,dst_rel,hash,size,mtime,new_dirs,src FROM ops WHERE batch=?1 AND undone=0 ORDER BY id DESC",
            )
            .map_err(es)?;
        let it = st
            .query_map([batch], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?))
            })
            .map_err(es)?;
        it.collect::<Result<_, _>>().map_err(es)?
    };
    let mut out = vec![];
    for (op, kind, src_id, dst_id, src_rel, dst_rel, hash, size, mtime, dirs, src) in rows {
        let r = (|| -> Res<String> {
            // 归档后又在总文件夹里改名的，按索引里的现在位置找
            let rel: String = c
                .query_row("SELECT rel FROM files WHERE id=?1 AND missing=0", [dst_id], |r| r.get(0))
                .optional()
                .map_err(es)?
                .unwrap_or(dst_rel.clone());
            let dst = join_rel(&lib.root, &rel);
            let m = fs::symlink_metadata(long(&dst)).map_err(|_| format!("文件不在原处，没有撤销：{rel}"))?;
            let same = m.is_file()
                && m.len() as i64 == size
                && match &hash {
                    Some(h) => fsx::full_hash(&dst).map_err(|e| format!("打不开：{e}"))? == *h,
                    None => fsx::mtime_ms(&m) == mtime,
                };
            if !same {
                return Err(format!("归档后改过，没有撤销：{rel}"));
            }
            if kind == "copy" {
                if !fsx::exists(Path::new(&src)) {
                    return Err(format!("原文件已经不在，保留这一份：{rel}"));
                }
                let tx = c.transaction().map_err(es)?;
                (|| -> rusqlite::Result<()> {
                    tx.execute(
                        "UPDATE files SET (people,breed,status,note)=(SELECT people,breed,status,note FROM files WHERE id=?2) WHERE id=?1 AND EXISTS(SELECT 1 FROM files WHERE id=?2)",
                        [src_id, dst_id],
                    )?;
                    tx.execute("INSERT OR IGNORE INTO tags SELECT ?1, tag FROM tags WHERE file_id=?2 AND EXISTS(SELECT 1 FROM files WHERE id=?1)", [src_id, dst_id])?;
                    tx.execute("DELETE FROM tags WHERE file_id=?1", [dst_id])?;
                    tx.execute("DELETE FROM files WHERE id=?1", [dst_id])?;
                    tx.execute("UPDATE ops SET undone=1 WHERE id=?1", [op])?;
                    Ok(())
                })()
                .map_err(es)?;
                fs::remove_file(long(&dst)).map_err(|e| format!("不能删除副本，文件可能正被打开：{e}"))?;
                tx.commit().map_err(es)?;
            } else {
                let back = join_rel(&lib.root, &src_rel);
                if fsx::exists(&back) {
                    return Err(format!("收件箱里已有同名文件，没有撤销：{src_rel}"));
                }
                if let Some(p) = back.parent() {
                    fs::create_dir_all(long(p)).map_err(es)?;
                }
                let tx = c.transaction().map_err(es)?;
                tx.execute("DELETE FROM files WHERE root='' AND rel=?1 AND id<>?2", params![src_rel, dst_id]).map_err(es)?;
                tx.execute("UPDATE files SET rel=?2, keep_name=0 WHERE id=?1", params![dst_id, src_rel]).map_err(es)?;
                tx.execute("UPDATE ops SET undone=1 WHERE id=?1", [op]).map_err(es)?;
                fs::rename(long(&dst), long(&back)).map_err(|e| format!("不能移回，文件可能正被打开：{e}"))?;
                tx.commit().map_err(es)?;
            }
            drop_dirs(lib, &serde_json::from_str::<Vec<String>>(&dirs).unwrap_or_default());
            Ok(format!("已撤销：{rel}"))
        })();
        out.push(match r {
            Ok(m) => Done { id: op, ok: true, msg: m },
            Err(m) => Done { id: op, ok: false, msg: m },
        });
    }
    Ok(out)
}

/// 在项目分类下新建项目文件夹和 .Rproj。
pub fn new_project(lib: &Lib, name: &str) -> Res<String> {
    let name = name.trim();
    check_segment(name)?;
    let r = &lib.rules.f;
    let dir = join_rel(&lib.root, &r.project_area).join(name);
    if fsx::exists(&dir) {
        return Err("已经有同名项目".into());
    }
    fs::create_dir_all(long(&dir)).map_err(es)?;
    for s in &r.project_subdirs {
        check_segment(s)?;
        fs::create_dir(long(&dir.join(s))).map_err(es)?;
    }
    let proj = "Version: 1.0\r\n\r\nRestoreWorkspace: No\r\nSaveWorkspace: No\r\nAlwaysSaveHistory: No\r\n\r\nEnableCodeIndexing: Yes\r\nUseSpacesForTab: Yes\r\nNumSpacesForTab: 2\r\nEncoding: UTF-8\r\n";
    fs::write(long(&dir.join(format!("{name}.Rproj"))), proj).map_err(es)?;
    Ok(plain(&dir))
}
