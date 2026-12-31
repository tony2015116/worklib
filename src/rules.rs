//! 规则文件，以及从文件名和路径识别时间、场别、内容、版本、主题。
use chrono::NaiveDate;
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

pub const DEFAULT: &str = include_str!("../assets/rules.toml");
pub const INDEX_DIR: &str = "99_索引";

#[derive(Deserialize, Clone)]
pub struct Topic {
    pub area: String,
    pub topic: String,
    pub keywords: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub struct RulesFile {
    pub inbox: String,
    pub archive_dir: String,
    pub areas: Vec<String>,
    pub project_area: String,
    pub project_subdirs: Vec<String>,
    pub project_keep_name: Vec<String>,
    pub farms: Vec<String>,
    pub farm_pattern: String,
    pub farm_many: String,
    pub farm_none: String,
    pub form_pattern: String,
    pub ignore_dirs: Vec<String>,
    pub ignore_file_prefix: Vec<String>,
    pub name_only_keywords: Vec<String>,
    pub topics: Vec<Topic>,
}

pub struct Rules {
    pub f: RulesFile,
    farm_re: Regex,
    form_re: Regex,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Parsed {
    pub time: String,
    pub farm: String,
    pub content: String,
    pub version: String,
    pub form_no: String,
    pub area: String,
    pub topic: String,
    /// 名称已经符合“时间_场别_内容_版本”
    pub canonical: bool,
    /// 文件名和文件夹里的场别不一致
    pub farm_conflict: bool,
}

impl Parsed {
    pub fn year(&self) -> String {
        self.time.chars().take(4).collect()
    }
}

static DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"((?:19|20)\d{2})\s*[年.\-/_]\s*(\d{1,2})\s*[月.\-/_]\s*(\d{1,2})\s*[日号]?").unwrap()
});
static DAY8: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})(\d{2})(\d{2})").unwrap());
static WEEK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})\s*(?:年\s*第?|[Ww]|[.\-_]?\s*第)\s*(\d{1,2})\s*周?").unwrap());
static MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})\s*[年.\-/_]\s*(\d{1,2})\s*(?:月份?)?").unwrap());
static MONTH6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})(\d{2})").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})\s*(?:年度?)?").unwrap());
static MD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})\s*月\s*(\d{1,2})\s*[日号]?").unwrap());
static M_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})\s*月份?").unwrap());
static W_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"第?\s*(\d{1,2})\s*周").unwrap());
static CANON_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{8}|\d{6}|\d{4}W\d{2}|\d{4})$").unwrap());
static CANON_VER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^v\d{2,3}$").unwrap());
static VER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9])([vV](\d{1,2})(?:\.\d+)*)(?:$|[^0-9A-Za-z])").unwrap());
static COPY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s*[(（]\d{1,3}[)）]|\s*-?\s*副本|最终版?\d*|定稿版?|终稿").unwrap()
});

type Span = (usize, usize);

fn digit_edges(s: &str, a: usize, b: usize) -> bool {
    let before = s[..a].chars().next_back().is_some_and(|c| c.is_ascii_digit());
    let last_digit = s[a..b].chars().next_back().is_some_and(|c| c.is_ascii_digit());
    let after = last_digit && s[b..].chars().next().is_some_and(|c| c.is_ascii_digit());
    !before && !after
}

fn valid_time(t: &str) -> bool {
    let n = |r: std::ops::Range<usize>| t.get(r).and_then(|x| x.parse::<u32>().ok()).unwrap_or(0);
    if t.contains('W') {
        return (1..=53).contains(&n(5..7));
    }
    match t.len() {
        8 => NaiveDate::from_ymd_opt(n(0..4) as i32, n(4..6), n(6..8)).is_some(),
        6 => (1..=12).contains(&n(4..6)),
        4 => (1900..2100).contains(&n(0..4)),
        _ => false,
    }
}

/// 在一段文字里找带年份的时间，优先更精确的写法。
fn find_time(s: &str) -> Option<(String, Span)> {
    type Build = fn(&regex::Captures) -> String;
    let list: [(&Regex, Build); 6] = [
        (&DAY, |c| format!("{}{:0>2}{:0>2}", &c[1], &c[2], &c[3])),
        (&DAY8, |c| format!("{}{}{}", &c[1], &c[2], &c[3])),
        (&WEEK, |c| format!("{}W{:0>2}", &c[1], &c[2])),
        (&MONTH, |c| format!("{}{:0>2}", &c[1], &c[2])),
        (&MONTH6, |c| format!("{}{}", &c[1], &c[2])),
        (&YEAR, |c| c[1].to_string()),
    ];
    for (i, (re, build)) in list.iter().enumerate() {
        for c in re.captures_iter(s) {
            let m = c.get(0).unwrap();
            // “2022年4月”不是周；周的写法必须带“周”或 W
            if i == 2 && !m.as_str().contains('周') && !m.as_str().to_uppercase().contains('W') {
                continue;
            }
            // “2022-16周”不是月；“2022.1.5版”之类由上面的日处理
            if i == 3 && s[m.end()..].trim_start().starts_with('周') {
                continue;
            }
            if !digit_edges(s, m.start(), m.end()) {
                continue;
            }
            let t = build(&c);
            if valid_time(&t) {
                return Some((t, (m.start(), m.end())));
            }
        }
    }
    None
}

/// 没有写年份的“4月13日”“3月”“16周”，年份由所在文件夹补上。
fn find_partial(s: &str) -> Option<(String, Span)> {
    let list: [(&Regex, fn(&regex::Captures) -> String); 3] = [
        (&MD, |c| format!("{:0>2}{:0>2}", &c[1], &c[2])),
        (&W_ONLY, |c| format!("W{:0>2}", &c[1])),
        (&M_ONLY, |c| format!("{:0>2}", &c[1])),
    ];
    for (re, build) in list {
        if let Some(c) = re.captures(s) {
            let m = c.get(0).unwrap();
            if digit_edges(s, m.start(), m.end()) {
                return Some((build(&c), (m.start(), m.end())));
            }
        }
    }
    None
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && hay.to_lowercase().contains(&needle.to_lowercase())
}

/// 清理成可以放进文件名一段里的文字。
pub fn clean_segment(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let bad = ch.is_whitespace() || ch.is_control() || "\\/:*?\"<>|_-—,，、;；。".contains(ch);
        if bad {
            if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(ch);
        }
    }
    let mut t = out.trim_matches(|c| c == '-' || c == '.').to_string();
    for e in ["()", "（）", "[]", "【】", "《》"] {
        t = t.replace(e, "");
    }
    t.trim_matches(|c| c == '-' || c == '.').to_string()
}

pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 12 && !name[i + 1..].contains(' ') => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

impl Rules {
    pub fn parse_toml(text: &str) -> Result<Rules, String> {
        let text = text.trim_start_matches('\u{feff}');
        let f: RulesFile = toml::from_str(text).map_err(|e| format!("规则文件写法有误：{e}"))?;
        for d in f.areas.iter().chain([&f.inbox, &f.archive_dir]) {
            crate::archive::check_segment(d).map_err(|e| format!("规则文件里的文件夹名“{d}”不能用：{e}"))?;
        }
        let farm_re = Regex::new(&f.farm_pattern).map_err(|e| format!("farm_pattern 有误：{e}"))?;
        let form_re = Regex::new(&f.form_pattern).map_err(|e| format!("form_pattern 有误：{e}"))?;
        Ok(Rules { f, farm_re, form_re })
    }

    fn farms_in(&self, s: &str) -> Vec<(String, Span)> {
        let mut v: Vec<(String, Span)> = vec![];
        for f in &self.f.farms {
            for (i, m) in s.match_indices(f.as_str()) {
                v.push((f.clone(), (i, i + m.len())));
            }
        }
        for m in self.farm_re.find_iter(s) {
            if !v.iter().any(|(_, (a, b))| m.start() < *b && *a < m.end()) {
                v.push((m.as_str().to_string(), (m.start(), m.end())));
            }
        }
        v
    }

    fn one_farm(&self, found: &[(String, Span)]) -> String {
        let mut names: Vec<&String> = found.iter().map(|x| &x.0).collect();
        names.sort();
        names.dedup();
        match names.len() {
            0 => String::new(),
            1 => names[0].clone(),
            _ => self.f.farm_many.clone(),
        }
    }

    pub fn is_farm(&self, s: &str) -> bool {
        s == self.f.farm_many
            || s == self.f.farm_none
            || self.f.farms.iter().any(|f| f == s)
            || self.farm_re.find(s).is_some_and(|m| m.as_str() == s)
    }

    /// 是否属于“只登记名称”。总文件夹的一级分类名不参与判断，否则整类都会命中。
    pub fn name_only(&self, rel: &str, in_library: bool) -> bool {
        rel.split('/').enumerate().any(|(i, seg)| {
            !(i == 0 && in_library && self.f.areas.iter().any(|a| a == seg))
                && self.f.name_only_keywords.iter().any(|k| contains_ci(seg, k))
        })
    }

    fn match_topic(&self, seg: &str) -> Option<&Topic> {
        self.f.topics.iter().find(|t| t.keywords.iter().any(|k| contains_ci(seg, k)))
    }

    /// rel 用 / 分隔，最后一段是文件名。
    pub fn parse(&self, rel: &str, in_library: bool) -> Parsed {
        let mut segs: Vec<&str> = rel.split('/').collect();
        let name = segs.pop().unwrap_or("");
        let (stem, _) = split_ext(name);
        let mut p = Parsed::default();

        // 位置决定的业务和主题
        if in_library && segs.first().is_some_and(|a| self.f.areas.iter().any(|x| x == a)) {
            p.area = segs[0].to_string();
            p.topic = segs.get(1).unwrap_or(&"").to_string();
        } else {
            // 放在某个项目文件夹里的，先算这个项目的
            let project = segs.iter().rev().find_map(|s| self.match_topic(s).filter(|t| t.area == self.f.project_area));
            let hit = project.or_else(|| self.match_topic(stem)).or_else(|| segs.iter().rev().find_map(|s| self.match_topic(s)));
            if let Some(t) = hit {
                p.area = t.area.clone();
                p.topic = t.topic.clone();
            }
        }

        let path_farm = segs.iter().rev().map(|s| self.one_farm(&self.farms_in(s))).find(|f| !f.is_empty());

        // 已经合规的名称直接拆开
        let parts: Vec<&str> = stem.split('_').collect();
        if parts.len() >= 4
            && CANON_TIME.is_match(parts[0])
            && valid_time(parts[0])
            && self.is_farm(parts[1])
            && CANON_VER.is_match(parts[parts.len() - 1])
            && parts[2..parts.len() - 1].iter().all(|s| !s.is_empty() && !s.contains(' '))
        {
            p.time = parts[0].into();
            p.farm = parts[1].into();
            p.content = parts[2..parts.len() - 1].join("_");
            p.version = parts[parts.len() - 1].into();
            p.canonical = true;
        } else {
            let mut cut: Vec<Span> = vec![];
            let mut text = stem.to_string();
            if let Some(m) = self.form_re.find(&text) {
                p.form_no = m.as_str().to_string();
                let r = m.range();
                text.replace_range(r, " ");
            }
            if let Some((t, sp)) = find_time(&text) {
                p.time = t;
                cut.push(sp);
            } else {
                p.time = self.time_from_dirs(&segs, find_partial(&text).map(|(t, sp)| {
                    cut.push(sp);
                    t
                }));
                if p.time.is_empty() {
                    cut.clear();
                }
            }
            let farms = self.farms_in(&text);
            p.farm = self.one_farm(&farms);
            cut.extend(farms.iter().map(|x| x.1));
            if let Some(c) = VER.captures(&text) {
                p.version = format!("v{:0>2}", &c[2]);
                let m = c.get(1).unwrap();
                cut.push((m.start(), m.end()));
            }
            cut.extend(COPY.find_iter(&text).map(|m| (m.start(), m.end())));
            cut.sort();
            let (mut out, mut at) = (String::new(), 0);
            for (a, b) in cut {
                if a > at {
                    out.push_str(&text[at..a]);
                    out.push(' ');
                }
                at = at.max(b);
            }
            out.push_str(&text[at..]);
            p.content = clean_segment(&out);
        }
        match path_farm {
            Some(f) if p.farm.is_empty() => p.farm = f,
            Some(f) => {
                p.farm_conflict = f != p.farm && f != self.f.farm_many && p.farm != self.f.farm_many && p.farm != self.f.farm_none
            }
            None => {}
        }
        p
    }

    fn time_from_dirs(&self, segs: &[&str], mut partial: Option<String>) -> String {
        for s in segs.iter().rev() {
            if let Some((t, _)) = find_time(s) {
                if let Some(q) = &partial {
                    let full = format!("{}{}", &t[..4], q);
                    if valid_time(&full) {
                        return full;
                    }
                }
                return t;
            }
            if partial.is_none() {
                partial = find_partial(s).map(|x| x.0);
            }
        }
        String::new()
    }
}

pub fn kind(ext: &str) -> &'static str {
    match ext.to_lowercase().as_str() {
        "xlsx" | "xls" | "xlsm" | "xlsb" | "csv" | "tsv" | "et" => "表格",
        "doc" | "docx" | "wps" | "txt" | "md" | "rtf" => "文档",
        "pdf" => "PDF",
        "ppt" | "pptx" | "dps" => "演示",
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "webp" => "图片",
        "r" | "rmd" | "qmd" | "rproj" | "py" | "sql" | "sas" | "f90" => "脚本",
        "rds" | "rdata" | "db" | "sqlite" | "dat" | "ped" | "vcf" | "bed" | "bim" | "fam" => "数据",
        "zip" | "rar" | "7z" | "gz" | "tar" => "压缩包",
        "mp4" | "avi" | "mov" | "mp3" | "wav" | "m4a" => "音视频",
        _ => "其他",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r() -> Rules {
        Rules::parse_toml(DEFAULT).unwrap()
    }
    fn p(s: &str) -> Parsed {
        r().parse(s, false)
    }

    #[test]
    fn plan_examples() {
        let a = p("土壤/2021年7月6日-西河二场-土壤检测送样表.xlsx");
        assert_eq!((&*a.time, &*a.farm, &*a.content, &*a.topic), ("20210706", "西河二场", "土壤检测送样表", "土壤检测"));
        let b = p("FM-QA-001[1]东山一场2021年20周病虫害汇总.xls");
        assert_eq!((&*b.time, &*b.farm, &*b.content), ("2021W20", "东山一场", "病虫害汇总"));
        assert_eq!(b.form_no, "FM-QA-001[1]");
        let c = p("2020年11月果园例会纪要.xlsx");
        assert_eq!((&*c.time, &*c.farm, &*c.content), ("202011", "", "果园例会纪要"));
    }

    #[test]
    fn time_forms() {
        for (s, t) in [
            ("数据20210706.xlsx", "20210706"),
            ("2025.9.3产量.xlsx", "20250903"),
            ("2022-04.xlsx", "202204"),
            ("202204汇总.xlsx", "202204"),
            ("2022年度总结.docx", "2022"),
            ("2022年第3周.xlsx", "2022W03"),
            ("20221345.xlsx", ""),
            ("电话13820210706.xlsx", ""),
            ("2022/3月/土壤检测.xlsx", "202203"),
            ("2021年/土壤7月6日.xlsx", "20210706"),
            ("2021/20周.xlsx", "2021W20"),
            ("土壤4月.xlsx", ""),
            ("2022年2月30日.xlsx", "202202"),
        ] {
            assert_eq!(p(s).time, t, "{s}");
        }
    }

    #[test]
    fn farm_and_version() {
        assert!(p("西河一场/2022年13周东山一场异常.xls").farm_conflict);
        assert_eq!(p("西河一场/2022年13周东山一场异常.xls").farm, "东山一场");
        assert_eq!(p("东山一场和西河二场对比.xlsx").farm, "多场");
        assert_eq!(p("南岭三场记录.xlsx").farm, "南岭三场");
        let a = p("产量汇总 最终版2 (1).xlsx");
        assert_eq!((&*a.content, &*a.version), ("产量汇总", ""));
        assert_eq!(p("方案 V2.1.docx").version, "v02");
        assert_eq!(p("方案-副本.docx").content, "方案");
    }

    #[test]
    fn canonical() {
        let a = r().parse("20_检测化验/土壤检测/2021/20210706_西河二场_土壤检测送样表_v01.xlsx", true);
        assert!(a.canonical);
        assert_eq!((&*a.area, &*a.topic, &*a.version), ("20_检测化验", "土壤检测", "v01"));
        assert!(!r().parse("20_检测化验/土壤检测/20211301_西河二场_单_v01.xlsx", true).canonical);
    }

    #[test]
    fn name_only() {
        let r = r();
        assert!(r.name_only("a/2022购销合同.pdf", false));
        assert!(r.name_only("发票/001.jpg", false));
        assert!(r.name_only("kpi/x.xlsx", false));
        assert!(!r.name_only("70_采购与合同/采购/2022/采购计划.xlsx", true));
        assert!(r.name_only("70_采购与合同/合同/2022/x.pdf", true));
    }
}
