use crate::archive::{self, Do};
use crate::index::{self, Item, LIB, Lib, Progress, Query, Settings};
use crate::{demo, fsx};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 示例规则保留第一版的写法，同时用来确认旧规则文件仍能读取
pub const EXAMPLE: &str = include_str!("../examples/规则-多场所.toml");

const FILES: &[(&str, &str)] = &[
    ("土壤/2021年7月6日-西河二场-土壤检测送样表.xlsx", "a1"),
    ("土壤/2021年7月6日-西河二场-土壤检测送样表 - 副本.xlsx", "a1"),
    ("土壤/2023年/西河一场/5月土壤检测.xlsx", "a2"),
    ("土壤/2023年/西河一场/2023年6月东山一场土壤检测结果.xlsx", "a3"),
    ("病虫害/FM-QA-001[1]东山一场2021年20周病虫害汇总.xls", "a4"),
    ("水质/20200905_东山一场_水质结果_v02.csv", "id,ph\n1,7.1\n"),
    ("汇报/2020年度果园工作总结 最终版2.pptx", "a5"),
    ("会议/2020年11月果园例会纪要.xlsx", "a6"),
    ("采购/2024.3.8试剂采购计划.xlsx", "a7"),
    ("采购/2024年设备采购合同.pdf", "secret1"),
    ("采购/发票/001.jpg", "secret2"),
    ("绩效/2024年1月绩效表.xlsx", "secret3"),
    ("其他/各系统账号.txt", "secret4"),
    ("其他/新建文档(3).docx", "a8"),
    ("其他/品种对比2024/气象站导出.csv", "day,rain\n1,10.2\n2,11.5\n"),
    ("其他/品种对比2024/分析.R", "x <- 1\n"),
    ("私人/日记.txt", "private"),
];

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
    demo::write(&src, FILES).unwrap();
    fs::create_dir_all(dir.join("库/99_索引")).unwrap();
    fs::write(dir.join("库/99_索引/规则.toml"), EXAMPLE).unwrap();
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
    let r = index::search(&v, &Query { filters: [("subject".to_string(), vec!["东山一场".to_string()])].into(), ..Default::default() });
    assert_eq!(r.total, 3);
    assert!(r.facets["subject"].len() > 1, "同一维度仍能看到其他选项");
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
    let (batch, done) = archive::apply(&t.lib, &v, &list, 0).unwrap();
    assert!(done.iter().all(|d| d.ok), "{:?}", done.iter().map(|d| &d.msg).collect::<Vec<_>>());
    assert_eq!(before, t.snapshot(), "原文件夹不能有任何变化");
    let dst = t.at("20_检测化验/土壤检测/2021/20210706_西河二场_土壤检测送样表_v01.xlsx");
    assert_eq!(fs::read(&dst).unwrap(), b"a1");
    let v = t.scan();
    let i = v.iter().find(|i| i.root == LIB && i.rel.contains("送样表")).unwrap();
    assert!(i.flags.is_empty(), "{:?}", i.flags);
    assert!(v.iter().any(|i| i.archived));

    // 再归档一次：已有同名，不覆盖
    let (_, again) = archive::apply(&t.lib, &v, &list[..1], 0).unwrap();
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
    let (batch, done) = archive::apply(&t.lib, &v, &plans.iter().map(doit).collect::<Vec<_>>(), 0).unwrap();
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
        let (_, r) = archive::apply(&t.lib, &v, &[Do { id, dir: d.into(), name: n.into() }], 0).unwrap();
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
    let (_, r) = archive::apply(&t.lib, &v, &[Do { id: i.id, dir: deep[..deep.rfind('/').unwrap()].replace("土壤", "20_检测化验"), name: "x.xlsx".into() }], 0).unwrap();
    assert!(r[0].ok, "{}", r[0].msg);
    assert!(t.scan().iter().any(|i| i.root == LIB && i.name == "x.xlsx"));
}

#[test]
fn generic_library_bulk() {
    let mut t = setup("bulk");
    let rp = t.at("99_索引/规则.toml");
    fs::write(&rp, crate::rules::DEFAULT).unwrap();
    let set = t.lib.set.clone();
    t.lib = Lib::open(&t.lib.root, true).unwrap();
    t.lib.set = set;
    demo::write(
        &t.dir.join("旧"),
        &[("客户/A/方案.docx", "1"), ("客户/A/方案 (1).docx", "2"), ("客户/A/方案 (2).docx", "3"), ("网站/package.json", "{}"), ("网站/src/首页.js", "x")],
    )
    .unwrap();
    let v = t.scan();
    let before = t.snapshot();
    let ids = index::search_ids(&v, &Query { q: "客户".into(), ..Default::default() });
    assert_eq!(ids.len(), 3);
    let p = archive::plan(&t.lib, &v, &ids);
    let mut names: Vec<&str> = p.iter().map(|p| &*p.name).collect();
    names.sort();
    assert_eq!(names, ["方案_v01.docx", "方案_v02.docx", "方案_v03.docx"], "同名不同内容自动编号");
    assert!(p.iter().all(|p| p.ok));
    // 分两段执行算同一批
    let l: Vec<Do> = p.iter().map(doit).collect();
    let (b, _) = archive::apply(&t.lib, &v, &l[..2], 0).unwrap();
    let (b2, _) = archive::apply(&t.lib, &t.lib.load_items().unwrap(), &l[2..], b).unwrap();
    assert_eq!(b, b2);
    let u = archive::undo(&t.lib, b).unwrap();
    assert_eq!((u.len(), u.iter().all(|d| d.ok)), (3, true));
    let js = archive::plan(&t.lib, &v, &[find(&v, "首页.js").id]);
    assert!(!js[0].ok, "代码项目里的文件不默认勾选");
    assert_eq!(before, t.snapshot());
}

#[test]
fn drop_in() {
    use crate::intake;
    let t = setup("drop");
    t.scan();
    let before = t.snapshot();
    let out = t.dir.join("桌面");
    demo::write(
        &out,
        &[
            ("资料/2024年8月1日西河二场土壤检测.xlsx", "new1"),
            ("资料/随手记.docx", "new2"),
            ("资料/2021年7月6日土壤检测.xlsx", "a1"),
            ("资料/2024年采购合同.pdf", "s1"),
            ("发票/003.jpg", "s2"),
            ("资料/~$临时.xlsx", "x"),
        ],
    )
    .unwrap();
    // 先归档一份 a1，再拖入相同内容
    let v = t.lib.load_items().unwrap();
    let i = find(&v, "土壤检测送样表.xlsx");
    let p = archive::plan(&t.lib, &v, &[i.id]);
    archive::apply(&t.lib, &v, &[doit(&p[0])], 0).unwrap();

    let go = || {
        let tray = intake::open_tray(&t.lib).unwrap();
        let paths = [out.join("资料").to_string_lossy().to_string(), out.join("发票/003.jpg").to_string_lossy().to_string()];
        let (got, no) = intake::copy_paths(&t.lib, &tray, &paths);
        intake::finish(&t.lib, &tray, &got, no).unwrap()
    };
    let o = go();
    assert_eq!(o.moved, [("2024年8月1日西河二场土壤检测.xlsx".to_string(), "20_检测化验/土壤检测/2024/20240801_西河二场_土壤检测_v01.xlsx".to_string())]);
    assert_eq!((o.pending.len(), o.same.len(), o.skipped.len()), (1, 1, 3), "{:?}", o.skipped);
    assert!(t.at(&o.moved[0].1).exists());
    assert!(t.at("00_收件箱/拖入-1/资料/随手记.docx").exists());
    assert!(!t.at("00_收件箱/拖入-1/资料/2021年7月6日土壤检测.xlsx").exists());
    for s in ["采购合同", "003.jpg"] {
        assert!(!walkdir::WalkDir::new(&t.lib.root).into_iter().flatten().any(|e| e.file_name().to_string_lossy().contains(s)), "{s} 不能被复制");
    }
    // 同样的再拖一次，不会存第二份
    let again = go();
    assert_eq!((again.moved.len(), again.same.len()), (0, 2));
    // 撤销后回到收件箱
    let u = archive::undo(&t.lib, o.batch).unwrap();
    assert!(u.iter().all(|d| d.ok));
    assert!(t.at("00_收件箱/拖入-1/资料/2024年8月1日西河二场土壤检测.xlsx").exists());
    assert_eq!(fs::read_dir(out.join("资料")).unwrap().count(), 5, "桌面上的原文件都在");
    assert_eq!(before, t.snapshot());
    // 总文件夹里的文件不能再拖进来
    let tray = intake::open_tray(&t.lib).unwrap();
    assert!(intake::copy_paths(&t.lib, &tray, &[t.at("20_检测化验").to_string_lossy().into()]).0.is_empty());
    assert!(intake::refuse(&t.lib, "../x.txt", None).is_some());
    assert!(intake::refuse(&t.lib, "a/C:/x.txt", None).is_some());
}
