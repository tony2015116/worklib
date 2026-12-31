use crate::archive::{self, Do};
use crate::index::{self, Item, LIB, Lib, Progress, Query, Settings};
use crate::{demo, fsx};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

struct T {
    dir: PathBuf,
    lib: Lib,
}
impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(fsx::long(&self.dir));
    }
}
fn setup(name: &str) -> T {
    let dir = std::env::temp_dir().join(format!("worklib-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let src = dir.join("旧");
    demo::write(&src, demo::FILES).unwrap();
    let mut lib = Lib::open(&dir.join("库").to_string_lossy(), true).unwrap();
    lib.set = Settings { sources: vec![src.to_string_lossy().into()], skip: vec!["私人".into()] };
    T { dir, lib }
}
impl T {
    fn scan(&self) -> Vec<Item> {
        let p = Mutex::new(Progress::default());
        index::scan(&self.lib, &p).unwrap();
        assert!(p.lock().unwrap().errors.is_empty(), "{:?}", p.lock().unwrap().errors);
        self.lib.load_items().unwrap()
    }
    fn src(&self, rel: &str) -> PathBuf {
        fsx::join_rel(&self.dir.join("旧").to_string_lossy(), rel)
    }
    fn at(&self, rel: &str) -> PathBuf {
        fsx::join_rel(&self.lib.root, rel)
    }
    /// 原文件夹的全部内容，用来确认没有被改动
    fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut v: Vec<_> = walkdir::WalkDir::new(self.dir.join("旧"))
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| (e.path().to_path_buf(), fs::read(e.path()).unwrap()))
            .collect();
        v.sort();
        v
    }
}
fn find<'a>(v: &'a [Item], part: &str) -> &'a Item {
    v.iter().find(|i| i.rel.contains(part)).unwrap_or_else(|| panic!("no {part}"))
}
fn doit(p: &archive::Plan) -> Do {
    Do { id: p.id, dir: p.dir.clone(), name: p.name.clone() }
}

#[test]
fn scan_dups_and_privacy() {
    let t = setup("scan");
    let v = t.scan();
    assert!(!v.iter().any(|i| i.rel.contains("私人")), "跳过的文件夹不能进索引");
    for s in ["采购合同", "001.jpg", "绩效表", "账号"] {
        let i = find(&v, s);
        assert!(i.sens && i.hash.is_none(), "{s}");
    }
    let (a, b) = (find(&v, "送样表.xlsx"), find(&v, "副本"));
    assert!(a.dup > 0 && a.dup == b.dup);
    assert_eq!(v.iter().filter(|i| i.dup > 0).count(), 2);
    assert!(find(&v, "6月东山一场").flags.contains(&"场别不一致".to_string()));

    let r = index::search(&v, &Query { q: "土壤检测 西河二场 2021".into(), ..Default::default() });
    assert_eq!(r.total, 2);
    let r = index::search(&v, &Query { filters: [("farm".to_string(), vec!["东山一场".to_string()])].into(), ..Default::default() });
    assert_eq!(r.total, 3);
    assert!(r.facets["farm"].len() > 1, "同一维度仍能看到其他选项");
    let r = index::search(&v, &Query { q: "采购合同".into(), ..Default::default() });
    assert_eq!((r.total, r.hidden), (0, 1));

    t.lib.export(&v).unwrap();
    let csv = fs::read_to_string(t.at("99_索引/文件索引.csv")).unwrap();
    for s in ["采购合同", "001.jpg", "绩效表", "账号", "日记"] {
        assert!(!csv.contains(s), "{s} 不应导出");
    }
}

#[cfg(unix)]
#[test]
fn name_only_never_read() {
    // 把敏感文件设为不可读：扫描若尝试打开会报错（root 用户除外，故同时检查访问时间）
    use std::os::unix::fs::MetadataExt;
    let t = setup("noread");
    let p = t.src("绩效/2024年1月绩效表.xlsx");
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let f = fs::File::options().write(true).open(&p).unwrap();
    f.set_times(fs::FileTimes::new().set_accessed(old).set_modified(old)).unwrap();
    drop(f);
    t.scan();
    t.scan();
    assert_eq!(fs::metadata(&p).unwrap().atime(), 1_000_000_000);
}

#[test]
fn archive_and_undo() {
    let t = setup("archive");
    let before = t.snapshot();
    let v = t.scan();
    let ids: Vec<i64> = v.iter().map(|i| i.id).collect();
    let plans = archive::plan(&t.lib, &v, &ids);
    let get = |s: &str| plans.iter().find(|p| p.from.contains(s)).unwrap();
    let p = get("送样表.xlsx");
    let q = get("副本");
    assert!(p.ok && !q.ok, "重复文件只默认勾选一份，不选副本");
    assert!(get("采购合同").blocked);
    assert!(!get("新建文档").ok);
    assert!(!get("6月东山一场").ok);
    let r = get("气象站导出");
    assert_eq!((&*r.dir, &*r.name), ("40_项目与试验/品种对比/原始数据", "气象站导出.csv"));

    // 标签跟着走
    let c = t.lib.connect().unwrap();
    c.execute("INSERT INTO tags VALUES(?1,'重点')", [p.id]).unwrap();
    let list: Vec<Do> = plans.iter().filter(|p| p.ok).map(doit).collect();
    let (batch, done) = archive::apply(&t.lib, &v, &list).unwrap();
    assert!(done.iter().all(|d| d.ok), "{:?}", done.iter().map(|d| &d.msg).collect::<Vec<_>>());
    assert_eq!(before, t.snapshot(), "原文件夹不能有任何变化");
    let dst = t.at("20_检测化验/土壤检测/2021/20210706_西河二场_土壤检测送样表_v01.xlsx");
    assert_eq!(fs::read(&dst).unwrap(), b"a1");
    let v = t.scan();
    let i = v.iter().find(|i| i.root == LIB && i.rel.contains("送样表")).unwrap();
    assert_eq!(i.flags, ["内容重复"], "原文件夹里还有一份副本");
    assert!(v.iter().any(|i| i.archived));

    // 再归档一次：已有同名，不覆盖
    let (_, again) = archive::apply(&t.lib, &v, &list[..1]).unwrap();
    assert!(!again[0].ok);

    // 改过的那份不撤销，其余撤销
    let changed = t.at("50_汇报与会议/会议纪要/2020/202011_通用_果园例会纪要_v01.xlsx");
    fs::write(&changed, "edited").unwrap();
    let u = archive::undo(&t.lib, batch).unwrap();
    assert_eq!(u.iter().filter(|d| !d.ok).count(), 1);
    assert!(changed.exists() && !dst.exists());
    assert!(!t.at("20_检测化验/土壤检测").exists(), "本程序建的空文件夹一并收回");
    assert!(t.at("20_检测化验").exists());
    assert_eq!(before, t.snapshot());
}

#[test]
fn inbox_move_undo_and_rename() {
    let t = setup("inbox");
    demo::write(Path::new(&t.lib.root), &[("00_收件箱/2024年5月20日东山一场产量记录.xlsx", "n1"), ("00_收件箱/2024年肥料合同.pdf", "s")]).unwrap();
    let v = t.scan();
    let ids: Vec<i64> = v.iter().filter(|i| i.inbox).map(|i| i.id).collect();
    let plans = archive::plan(&t.lib, &v, &ids);
    assert_eq!(plans.len(), 2);
    assert!(plans.iter().all(|p| p.kind == "move" && p.ok), "{:?}", plans.iter().map(|p| &p.warn).collect::<Vec<_>>());
    let (batch, done) = archive::apply(&t.lib, &v, &plans.iter().map(doit).collect::<Vec<_>>()).unwrap();
    assert!(done.iter().all(|d| d.ok));
    let a = t.at("10_生产记录/产量记录/2024/20240520_东山一场_产量记录_v01.xlsx");
    assert!(a.exists());
    let id = ids[0];
    t.lib.connect().unwrap().execute("INSERT INTO tags VALUES(?1,'x')", [id]).unwrap();
    // 用户自己改名后，标签还在
    let b = a.with_file_name("20240521_东山一场_产量记录_v01.xlsx");
    fs::rename(&a, &b).unwrap();
    let v = t.scan();
    let i = find(&v, "20240521_");
    assert_eq!((i.id, i.tags.len()), (id, 1));
    let c = v.iter().find(|i| i.root == LIB && i.rel.contains("合同.pdf") || i.rel.contains("肥料合同_v01")).unwrap();
    assert!(c.sens);
    let u = archive::undo(&t.lib, batch).unwrap();
    assert!(u.iter().all(|d| d.ok), "{:?}", u.iter().map(|d| &d.msg).collect::<Vec<_>>());
    assert!(t.at("00_收件箱/2024年5月20日东山一场产量记录.xlsx").exists() && t.at("00_收件箱/2024年肥料合同.pdf").exists());
}

#[test]
fn bad_targets_refused() {
    let t = setup("bad");
    let v = t.scan();
    let id = find(&v, "水质结果").id;
    for (d, n) in [
        ("../外面", "a.csv"), ("20_检测化验/../../x", "a.csv"), ("C:\\x", "a.csv"), ("99_索引", "a.csv"),
        ("别的", "a.csv"), ("", "a.csv"), ("20_检测化验", "a.exe"), ("20_检测化验", "CON.csv"), ("20_检测化验", "a/b.csv"),
        ("20_检测化验/x ", "../a.csv"),
    ] {
        let (_, r) = archive::apply(&t.lib, &v, &[Do { id, dir: d.into(), name: n.into() }]).unwrap();
        assert!(!r[0].ok, "{d} {n}");
    }
}

#[test]
fn unplugged_source_keeps_records() {
    let t = setup("unplug");
    let n = t.scan().len();
    fs::rename(t.dir.join("旧"), t.dir.join("旧2")).unwrap();
    let p = Mutex::new(Progress::default());
    index::scan(&t.lib, &p).unwrap();
    assert_eq!(p.lock().unwrap().errors.len(), 1);
    assert_eq!(t.lib.load_items().unwrap().len(), n);
}

#[test]
fn project_created_once() {
    let t = setup("proj");
    let p = archive::new_project(&t.lib, "2026_品种对比").unwrap();
    assert!(Path::new(&p).join("2026_品种对比.Rproj").exists() && Path::new(&p).join("原始数据").is_dir());
    assert!(archive::new_project(&t.lib, "2026_品种对比").is_err());
    assert!(archive::new_project(&t.lib, "..").is_err());
}

#[test]
fn very_long_paths() {
    let t = setup("long");
    let deep = format!("土壤/{}/2022年4月13日-西河二场-很深的表.xlsx", vec!["很长很长很长很长很长很长的文件夹"; 14].join("/"));
    demo::write(&t.dir.join("旧"), &[(&deep, "deep")]).unwrap();
    assert!(t.src(&deep).to_string_lossy().chars().count() > 260);
    let v = t.scan();
    let i = find(&v, "很深的表");
    let (_, r) = archive::apply(&t.lib, &v, &[Do { id: i.id, dir: deep[..deep.rfind('/').unwrap()].replace("土壤", "20_检测化验"), name: "x.xlsx".into() }]).unwrap();
    assert!(r[0].ok, "{}", r[0].msg);
    assert!(t.scan().iter().any(|i| i.root == LIB && i.name == "x.xlsx"));
}
