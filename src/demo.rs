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

pub const FILES: &[(&str, &str)] = &[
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
    write(&src, FILES)?;
    let mut l = Lib::open(&lib.to_string_lossy(), true)?;
    write(&lib, &[("00_收件箱/2024年5月20日东山一场产量记录.xlsx", "n1"), ("00_收件箱/2024年肥料合同.pdf", "secret5")])?;
    l.set = Settings { sources: vec![src.to_string_lossy().into()], skip: vec!["私人".into()] };
    l.save_settings()?;
    Ok(l)
}
