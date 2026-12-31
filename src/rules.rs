//! 规则文件，以及从文件名和路径识别时间、场别、内容、版本、主题。
use chrono::NaiveDate;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub const DEFAULT: &str = include_str!("../assets/rules.toml");
pub const INDEX_DIR: &str = "99_索引";

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Topic {
    pub area: String,
    pub topic: String,
    pub keywords: Vec<String>,
}

fn old_many() -> String {
    "多场".into()
}

/// 规则文件。别名和缺省值用来读第一版的规则文件。
#[derive(Deserialize, Clone, PartialEq, Debug)]
pub struct RulesFile {
    pub inbox: String,
    pub archive_dir: String,
    pub areas: Vec<String>,
    #[serde(default)]
    pub fallback_area: String,
    pub project_area: String,
    pub project_subdirs: Vec<String>,
    pub project_keep_name: Vec<String>,
    /// 自定义维度的名称，例如“门店”。空表示不用
    #[serde(default)]
    pub subject_label: String,
    #[serde(default, alias = "farms")]
    pub subject_values: Vec<String>,
    #[serde(default, alias = "farm_pattern")]
    pub subject_pattern: String,
    #[serde(default = "old_many", alias = "farm_many")]
    pub subject_many: String,
    #[serde(alias = "farm_none")]
    pub subject_none: String,
    #[serde(default)]
    pub time_optional: bool,
    pub form_pattern: String,
    pub ignore_dirs: Vec<String>,
    pub ignore_file_prefix: Vec<String>,
    pub name_only_keywords: Vec<String>,
    pub topics: Vec<Topic>,
}

impl RulesFile {
    /// 写回带说明的规则文件。说明文字取自默认规则，只替换各项的值。
    pub fn render(&self) -> String {
        let q = |s: &str| toml::Value::from(s).to_string();
        let l = |v: &[String]| format!("[{}]", v.iter().map(|s| q(s)).collect::<Vec<_>>().join(", "));
        let mut out = String::new();
        for line in DEFAULT.replace("\r\n", "\n").lines() {
            if line.starts_with("[[topics]]") {
                break;
            }
            let v = match line.split(" = ").next().unwrap_or("") {
                "inbox" => q(&self.inbox),
                "archive_dir" => q(&self.archive_dir),
                "areas" => l(&self.areas),
                "fallback_area" => q(&self.fallback_area),
                "project_area" => q(&self.project_area),
                "project_subdirs" => l(&self.project_subdirs),
                "project_keep_name" => l(&self.project_keep_name),
                "subject_label" => q(&self.subject_label),
                "subject_values" => l(&self.subject_values),
                "subject_pattern" => q(&self.subject_pattern),
                "subject_many" => q(&self.subject_many),
                "subject_none" => q(&self.subject_none),
                "time_optional" => self.time_optional.to_string(),
                "form_pattern" => q(&self.form_pattern),
                "ignore_dirs" => l(&self.ignore_dirs),
                "ignore_file_prefix" => l(&self.ignore_file_prefix),
                "name_only_keywords" => l(&self.name_only_keywords),
                _ => {
                    out.push_str(line);
                    out.push('\n');
                    continue;
                }
            };
            out.push_str(&format!("{} = {v}\n", line.split(" = ").next().unwrap()));
        }
        for t in &self.topics {
            out.push_str(&format!("[[topics]]\narea = {}\ntopic = {}\nkeywords = {}\n", q(&t.area), q(&t.topic), l(&t.keywords)));
        }
        out
    }
}

pub struct Rules {
    pub f: RulesFile,
    subject_re: Option<Regex>,
    form_re: Regex,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Parsed {
    pub time: String,
    pub subject: String,
    pub content: String,
    pub version: String,
    pub form_no: String,
    pub area: String,
    pub topic: String,
    /// 业务和主题的依据：location 所在位置、rule 规则、dir 原文件夹名、kind 文件类型、空串表示没认出
    pub basis: &'static str,
    /// 名称已经符合规则
    pub canonical: bool,
    /// 文件名和文件夹里的自定义维度不一致
    pub subject_conflict: bool,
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
static QUARTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"((?:19|20)\d{2})\s*(?:年度?|[.\-_])?\s*(?:[Qq]([1-4])|第?([一二三四1-4])季度?)").unwrap()
});
static MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})\s*[年.\-/_]\s*(\d{1,2})\s*(?:月份?)?").unwrap());
static MONTH6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})(\d{2})").unwrap());
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})\s*(?:年度?)?").unwrap());
static MD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})\s*月\s*(\d{1,2})\s*[日号]?").unwrap());
static M_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})\s*月份?").unwrap());
static W_ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"第?\s*(\d{1,2})\s*周").unwrap());
static CANON_TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{8}|\d{6}|\d{4}W\d{2}|\d{4}Q[1-4]|\d{4})$").unwrap());
static CANON_VER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^v\d{2,3}$").unwrap());
static VER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9])([vV](\d{1,2})(?:\.\d+)*)(?:$|[^0-9A-Za-z])").unwrap());
static COPY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s*[(（]\d{1,3}[)）]|\s*-?\s*副本|最终版?\d*|定稿版?|终稿|(?i:\s*-\s*copy\b|[\s_-]+final\d*\b)").unwrap()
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
    if t.contains('Q') {
        return true;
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
    let list: [(&Regex, Build); 7] = [
        (&DAY, |c| format!("{}{:0>2}{:0>2}", &c[1], &c[2], &c[3])),
        (&DAY8, |c| format!("{}{}{}", &c[1], &c[2], &c[3])),
        (&WEEK, |c| format!("{}W{:0>2}", &c[1], &c[2])),
        (&QUARTER, |c| {
            let n = c.get(2).or(c.get(3)).map_or("1", |m| m.as_str());
            format!("{}Q{}", &c[1], match n { "一" => "1", "二" => "2", "三" => "3", "四" => "4", x => x })
        }),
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
            if i == 4 && s[m.end()..].trim_start().starts_with('周') {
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
        let mut f: RulesFile = toml::from_str(text).map_err(|e| format!("规则文件写法有误：{e}"))?;
        if text.lines().any(|l| l.starts_with("farm")) && f.subject_label.is_empty() {
            f.subject_label = "场别".into();
        }
        Rules::new(f)
    }

    pub fn new(f: RulesFile) -> Result<Rules, String> {
        for d in f.areas.iter().chain([&f.inbox, &f.archive_dir]) {
            crate::archive::check_segment(d).map_err(|e| format!("规则文件里的文件夹名“{d}”不能用：{e}"))?;
        }
        for v in &f.subject_values {
            crate::archive::check_segment(v).map_err(|e| format!("“{v}”不能用在文件名里：{e}"))?;
            if v.contains('_') {
                return Err(format!("“{v}”里不能有下划线，下划线用来分隔文件名各段"));
            }
        }
        for t in &f.topics {
            if !f.areas.contains(&t.area) {
                return Err(format!("主题“{}”的一级分类“{}”不在 areas 里", t.topic, t.area));
            }
            crate::archive::check_segment(&t.topic).map_err(|e| format!("主题“{}”不能用：{e}", t.topic))?;
        }
        if !f.fallback_area.is_empty() && !f.areas.contains(&f.fallback_area) {
            return Err(format!("fallback_area“{}”不在 areas 里", f.fallback_area));
        }
        let subject_re = if f.subject_pattern.is_empty() {
            None
        } else {
            Some(Regex::new(&f.subject_pattern).map_err(|e| format!("subject_pattern 有误：{e}"))?)
        };
        let form_re = Regex::new(&f.form_pattern).map_err(|e| format!("form_pattern 有误：{e}"))?;
        Ok(Rules { f, subject_re, form_re })
    }

    fn subjects_in(&self, s: &str) -> Vec<(String, Span)> {
        let mut v: Vec<(String, Span)> = vec![];
        if !self.has_subject() {
            return v;
        }
        // 长的先认，“东城二店”不会被“城二店”抢走
        let mut names: Vec<&String> = self.f.subject_values.iter().filter(|x| !x.is_empty()).collect();
        names.sort_by_key(|x| std::cmp::Reverse(x.len()));
        for f in names {
            for (i, m) in s.match_indices(f.as_str()) {
                let sp = (i, i + m.len());
                if !v.iter().any(|(_, (a, b))| sp.0 < *b && *a < sp.1) {
                    v.push((f.clone(), sp));
                }
            }
        }
        for m in self.subject_re.iter().flat_map(|r| r.find_iter(s)) {
            if !v.iter().any(|(_, (a, b))| m.start() < *b && *a < m.end()) {
                v.push((m.as_str().to_string(), (m.start(), m.end())));
            }
        }
        v
    }

    fn one_subject(&self, found: &[(String, Span)]) -> String {
        let mut names: Vec<&String> = found.iter().map(|x| &x.0).collect();
        names.sort();
        names.dedup();
        match names.len() {
            0 => String::new(),
            1 => names[0].clone(),
            _ => self.f.subject_many.clone(),
        }
    }

    pub fn has_subject(&self) -> bool {
        !self.f.subject_label.is_empty()
    }

    /// 按规则拼出不带扩展名的名称。时间为空时省略。
    pub fn compose(&self, time: &str, subject: &str, content: &str, version: &str) -> String {
        let mut v = vec![];
        if !time.is_empty() {
            v.push(time);
        }
        if self.has_subject() {
            v.push(if subject.is_empty() { &self.f.subject_none } else { subject });
        }
        v.extend([content, version]);
        v.join("_")
    }

    pub fn is_subject(&self, s: &str) -> bool {
        s == self.f.subject_many
            || s == self.f.subject_none
            || self.f.subject_values.iter().any(|f| f == s)
            || self.subject_re.as_ref().and_then(|r| r.find(s)).is_some_and(|m| m.as_str() == s)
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
        // 收件箱和“拖入-1”这一层只是暂存位置，不提供分类信息
        if in_library && segs.first() == Some(&self.f.inbox.as_str()) {
            segs.remove(0);
            if segs.first().is_some_and(|s| s.starts_with(crate::intake::PREFIX)) {
                segs.remove(0);
            }
        }
        let (stem, _) = split_ext(name);
        let mut p = Parsed::default();

        // 位置决定的业务和主题
        if in_library && segs.first().is_some_and(|a| self.f.areas.iter().any(|x| x == a)) {
            p.area = segs[0].to_string();
            p.topic = segs.get(1).unwrap_or(&"").to_string();
            p.basis = "location";
        } else {
            // 放在某个项目文件夹里的，先算这个项目的
            let project = segs.iter().rev().find_map(|s| self.match_topic(s).filter(|t| t.area == self.f.project_area));
            let hit = project.or_else(|| self.match_topic(stem)).or_else(|| segs.iter().rev().find_map(|s| self.match_topic(s)));
            if let Some(t) = hit {
                p.area = t.area.clone();
                p.topic = t.topic.clone();
                p.basis = "rule";
            } else if !self.f.fallback_area.is_empty() {
                p.area = self.f.fallback_area.clone();
                match segs.iter().rev().map(|s| self.dir_topic(s)).find(|s| !s.is_empty()) {
                    Some(d) => (p.topic, p.basis) = (d, "dir"),
                    None => (p.topic, p.basis) = (kind(split_ext(name).1).to_string(), "kind"),
                }
            }
        }

        let path_subject = segs.iter().rev().map(|s| self.one_subject(&self.subjects_in(s))).find(|f| !f.is_empty());

        // 已经合规的名称直接拆开
        let mut parts: Vec<&str> = stem.split('_').collect();
        let version = parts.pop().filter(|v| CANON_VER.is_match(v));
        let time = parts.first().copied().filter(|t| CANON_TIME.is_match(t) && valid_time(t));
        let rest = &parts[(time.is_some() as usize).min(parts.len())..];
        let (subject, rest) = match (self.has_subject(), rest.split_first()) {
            (true, Some((s, r))) if self.is_subject(s) => (Some(*s), r),
            _ => (None, rest),
        };
        if let Some(version) = version
            && (time.is_some() || self.f.time_optional)
            && (subject.is_some() || !self.has_subject())
            && !rest.is_empty()
            && rest.iter().all(|s| !s.is_empty() && !s.contains(' '))
        {
            p.time = time.unwrap_or_default().into();
            p.subject = subject.unwrap_or_default().into();
            p.content = rest.join("_");
            p.version = version.into();
            p.canonical = true;
            if p.time.is_empty() {
                p.time = self.time_from_dirs(&segs, None);
            }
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
            let subject_values = self.subjects_in(&text);
            p.subject = self.one_subject(&subject_values);
            cut.extend(subject_values.iter().map(|x| x.1));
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
        match path_subject {
            Some(f) if p.subject.is_empty() => p.subject = f,
            Some(f) => {
                p.subject_conflict = f != p.subject && f != self.f.subject_many && p.subject != self.f.subject_many && p.subject != self.f.subject_none
            }
            None => {}
        }
        p
    }

    /// 把文件夹名整理成主题：去掉序号、时间和自定义维度；没有实际含义的返回空串。
    pub fn dir_topic(&self, seg: &str) -> String {
        static NUM: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^\s*[(（]?\d{1,3}\s*(?:[)）.、\-_]+\s*|\s+)").unwrap());
        static VAGUE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(?:其他|其它|杂项|零散.*|临时.*|常用.*|新建文件夹.*|未命名.*|桌面|下载|文档|文件|资料|数据|图片|照片|工作|工作文件|工作资料|工作相关|备份|旧|new folder.*|untitled.*|misc|other|others|temp|tmp|desktop|downloads?|documents?|files?|data|images?|backup|old|微信文件|filerecv|msgattach|file|\d+|[a-z]|.)$").unwrap()
        });
        let mut t = seg.to_string();
        if let Some((_, (a, b))) = find_time(&t).or_else(|| find_partial(&t)) {
            t.replace_range(a..b, " ");
        }
        for (_, (a, b)) in self.subjects_in(&t).into_iter().rev().take(1) {
            t.replace_range(a..b, " ");
        }
        let t = NUM.replace(&t, "");
        let t = clean_segment(&COPY.replace_all(&t, " "));
        if VAGUE.is_match(&t) { String::new() } else { t.chars().take(40).collect() }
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
        "xlsx" | "xls" | "xlsm" | "xlsb" | "xltx" | "csv" | "tsv" | "et" | "ods" | "numbers" => "表格",
        "doc" | "docx" | "docm" | "dotx" | "wps" | "txt" | "md" | "rtf" | "odt" | "pages" | "html" | "htm" | "epub" => "文档",
        "pdf" => "PDF",
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "potx" | "dps" | "key" | "odp" => "演示",
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "webp" | "svg" | "psd" | "ai" | "raw" | "dwg" | "dxf" => "图片",
        "r" | "rmd" | "qmd" | "rproj" | "py" | "ipynb" | "sql" | "sas" | "f90" | "m" | "jl" | "do" | "sh" | "js" => "脚本",
        "rds" | "rdata" | "json" | "xml" | "parquet" | "feather" | "sav" | "dta" | "sas7bdat" | "mat" | "h5" | "accdb" | "mdb" | "db" | "sqlite" | "dat" | "ped" | "vcf" | "bed" | "bim" | "fam" => "数据",
        "zip" | "rar" | "7z" | "gz" | "tar" => "压缩包",
        "eml" | "msg" => "邮件",
        "mp4" | "avi" | "mkv" | "wmv" | "mov" | "mp3" | "wav" | "m4a" => "音视频",
        _ => "其他",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r() -> Rules {
        Rules::parse_toml(crate::tests::EXAMPLE).unwrap()
    }
    fn g() -> Rules {
        Rules::parse_toml(DEFAULT).unwrap()
    }

    #[test]
    fn generic_defaults() {
        for (path, time, area, topic, content, name) in [
            ("客户资料/宏远贸易/2024年3月对账单.xlsx", "202403", "20_业务", "宏远贸易", "对账单", "202403_对账单_v01"),
            ("Marketing/2024-05-01 Launch Plan final.pptx", "20240501", "20_业务", "Marketing", "Launch-Plan", "20240501_Launch-Plan_v01"),
            ("新建文件夹/2023年第三季度销售分析.pptx", "2023Q3", "20_业务", "演示", "销售分析", "2023Q3_销售分析_v01"),
            ("03、装修方案/效果图 (2).psd", "", "20_业务", "装修方案", "效果图", "效果图_v01"),
            ("行政/2022年会议纪要V2.docx", "2022", "50_行政", "会议", "会议纪要", "2022_会议纪要_v02"),
            ("a.bin", "", "20_业务", "其他", "a", "a_v01"),
        ] {
            let p = g().parse(path, false);
            assert_eq!((&*p.time, &*p.area, &*p.topic, &*p.content), (time, area, topic, content), "{path}");
            let v = if p.version.is_empty() { "v01" } else { &p.version };
            let n = g().compose(&p.time, &p.subject, &p.content, v);
            assert_eq!(n, name);
            assert!(g().parse(&format!("20_业务/x/{n}.xlsx"), true).canonical, "{n}");
        }
    }

    #[test]
    fn render_round_trip() {
        for text in [DEFAULT, crate::tests::EXAMPLE] {
            let a = Rules::parse_toml(text).unwrap().f;
            let b = Rules::parse_toml(&a.render()).unwrap().f;
            assert_eq!(a, b);
        }
        let mut f = g().f;
        f.subject_values = vec!["a\"b'c".into(), "中文\\x".into()];
        assert_eq!(toml::from_str::<RulesFile>(&f.render()).unwrap(), f);
    }

    #[test]
    fn first_version_file_still_reads() {
        let a = Rules::parse_toml(crate::tests::EXAMPLE).unwrap();
        assert_eq!((&*a.f.subject_label, a.f.time_optional, &*a.f.fallback_area), ("场别", false, ""));
    }
    fn p(s: &str) -> Parsed {
        r().parse(s, false)
    }

    #[test]
    fn plan_examples() {
        let a = p("土壤/2021年7月6日-西河二场-土壤检测送样表.xlsx");
        assert_eq!((&*a.time, &*a.subject, &*a.content, &*a.topic), ("20210706", "西河二场", "土壤检测送样表", "土壤检测"));
        let b = p("FM-QA-001[1]东山一场2021年20周病虫害汇总.xls");
        assert_eq!((&*b.time, &*b.subject, &*b.content), ("2021W20", "东山一场", "病虫害汇总"));
        assert_eq!(b.form_no, "FM-QA-001[1]");
        let c = p("2020年11月果园例会纪要.xlsx");
        assert_eq!((&*c.time, &*c.subject, &*c.content), ("202011", "", "果园例会纪要"));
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
    fn subject_and_version() {
        assert!(p("西河一场/2022年13周东山一场异常.xls").subject_conflict);
        assert_eq!(p("西河一场/2022年13周东山一场异常.xls").subject, "东山一场");
        assert_eq!(p("东山一场和西河二场对比.xlsx").subject, "多场");
        assert_eq!(p("南岭三场记录.xlsx").subject, "南岭三场");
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
