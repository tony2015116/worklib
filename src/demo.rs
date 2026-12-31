//! 虚构的示例数据，用来试用和测试。
use crate::fsx::long;
use crate::index::{Lib, Res, Settings, es};
use std::path::{Path, PathBuf};

const MARK: &str = "worklib-示例";

fn base() -> PathBuf {
    std::env::temp_dir().join(MARK)
}
pub fn is_demo(root: &str) -> bool {
    Path::new(root).starts_with(base())
}

/// 一家虚构连锁书店的办公文件。
fn files() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![];
    for (a, s) in ["南山路店", "人民路店", "滨江店"].iter().enumerate() {
        for m in 1..=6 {
            v.push((format!("1.报表/{}年/{s}{m}月销售日报汇总.xlsx", 2023 + a), format!("销售{a}{m}")));
            v.push((format!("零散工作/2024年{m}月{s}库存盘点表.xlsx"), format!("库存{a}{m}")));
        }
        v.push((format!("零散工作/{s}会员活动方案V{}.pptx", a + 1), format!("活动{a}")));
        v.push((format!("门店照片/{s}/IMG_000{a}.jpg"), format!("照片{a}")));
    }
    for (p, t) in [
        ("零散工作/人民路店会员活动方案V2 - 副本.pptx", "活动1"),
        ("1.报表/2024年/滨江店/2024年7月南山路店销售日报汇总.xlsx", "放错的"),
        ("会议/2024年3月15日门店经理会议纪要.docx", "纪要"),
        ("会议/2024年第二季度工作汇报 最终版.pptx", "汇报"),
        ("合同/2024年图书采购合同.pdf", "secret1"),
        ("合同/发票/001.jpg", "secret2"),
        ("人事/2024年1月绩效表.xlsx", "secret3"),
        ("零散工作/各系统账号.txt", "secret4"),
        ("零散工作/新建文档(3).docx", "空白"),
        ("选址分析项目/选址.Rproj", "Version: 1.0\n"),
        ("选址分析项目/客流.csv", "店,客流\nA,120\nB,98\n"),
        ("私人/日记.txt", "private"),
    ] {
        v.push((p.into(), t.into()));
    }
    v
}

pub fn write(root: &Path, files: &[(&str, &str)]) -> Res<()> {
    for (rel, text) in files {
        let p = crate::fsx::join_rel(&root.to_string_lossy(), rel);
        std::fs::create_dir_all(long(p.parent().unwrap())).map_err(es)?;
        std::fs::write(long(&p), text).map_err(es)?;
    }
    Ok(())
}

/// 每次都建一个新的示例文件夹，不删旧的。
pub fn create() -> Res<Lib> {
    let dir = base().join(chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string());
    let (src, lib) = (dir.join("旧文件夹"), dir.join("工作资料"));
    let f = files();
    write(&src, &f.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect::<Vec<_>>())?;
    let mut l = Lib::open(&lib.to_string_lossy(), true)?;
    write(&lib, &[("00_收件箱/2024年5月20日滨江店销售分析.xlsx", "n1"), ("00_收件箱/2024年装修合同.pdf", "secret5")])?;
    l.set = Settings { sources: vec![src.to_string_lossy().into()], skip: vec!["私人".into()] };
    l.save_settings()?;
    Ok(l)
}
