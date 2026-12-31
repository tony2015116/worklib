//! 按现有文件的名称和目录建议主题规则和自定义维度。只用名称，不读内容。
use crate::index::{Item, LIB};
use crate::rules::{Rules, RulesFile, Topic};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone)]
pub struct TopicHint {
    pub area: String,
    pub topic: String,
    pub keywords: Vec<String>,
    pub count: usize,
    /// dir 来自文件夹名，word 来自文件名
    pub from: &'static str,
    pub examples: Vec<String>,
}
#[derive(Serialize, Clone)]
pub struct SubjectHint {
    pub label: String,
    pub values: Vec<String>,
    pub count: usize,
}
#[derive(Serialize)]
pub struct Hints {
    pub topics: Vec<TopicHint>,
    pub subjects: Vec<SubjectHint>,
    /// 参与分析的文件数
    pub total: usize,
}

/// 只有这些词、没有具体所指的，不适合当主题
const VAGUE: &[&str] = &[
    "数据", "统计", "汇总", "明细", "记录", "报告", "文件", "资料", "表格", "图片", "照片", "附件", "新建", "工作", "情况", "报表", "清单", "模板",
    "内容", "信息", "登记", "整理", "分析", "截图", "扫描", "表", "图", "的", "和", "与", "及", "各", "新", "版", "年", "月", "日", "周", "第", "份", "号",
];
const EN_VAGUE: &[&str] = &[
    "the", "and", "for", "of", "to", "in", "on", "with", "new", "copy", "final", "draft", "data", "file", "report", "sheet", "book", "img", "dsc", "image",
    "document", "screenshot", "untitled", "version", "rev", "list", "table", "page", "scan", "wechat", "mmexport",
];

/// 常见的“一组并列对象”的结尾
const SUFFIX: &[(&str, &str)] = &[
    ("分公司", "公司"), ("子公司", "公司"), ("项目部", "项目部"), ("有限公司", "客户"), ("公司", "公司"), ("集团", "公司"), ("车间", "车间"), ("门店", "门店"), ("校区", "校区"),
    ("医院", "医院"), ("学校", "学校"), ("小学", "学校"), ("中学", "学校"), ("大学", "学校"), ("号楼", "楼栋"), ("楼层", "楼层"), ("仓库", "仓库"), ("店", "门店"), ("场", "场别"), ("厂", "工厂"),
    ("部", "部门"), ("站", "站点"), ("省", "地区"), ("市", "地区"), ("区", "地区"), ("县", "地区"), ("镇", "地区"), ("村", "地区"), ("科", "科室"), ("班", "班级"), ("组", "小组"),
];
const NOT_SUBJECT: &[&str] = &[
    "市场", "现场", "会场", "全部", "内部", "外部", "干部", "总部", "公司", "本部", "小区", "地区", "网站", "上市", "城市", "超市", "本市", "本公司", "集团", "分公司", "子公司",
    "医院", "学校", "车间", "门店", "仓库", "部分", "立场", "商场", "机场", "广场", "学科", "本科", "专科", "换届", "上班", "加班", "值班", "小组", "各组", "分组", "工厂", "书店", "整改区",
];

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

fn vague(w: &str) -> bool {
    let mut t = w.to_string();
    for v in VAGUE {
        t = t.replace(v, "");
    }
    t.chars().count() < 2
}

/// 去掉词首尾没有具体所指的部分：“土壤检测汇总表”变成“土壤检测”。
fn trim_vague(w: &str) -> String {
    let mut t = w;
    loop {
        let before = t;
        for v in VAGUE {
            for x in [t.strip_suffix(v), t.strip_prefix(v)].into_iter().flatten() {
                if x.chars().count() >= 2 {
                    t = x;
                }
            }
        }
        if t == before {
            return t.to_string();
        }
    }
}

/// 从一批短语里找反复出现、边界清楚的词，返回词和出现它的短语编号。
fn words(texts: &[String], min: usize) -> HashMap<String, Vec<u32>> {
    let runs: Vec<Vec<Vec<char>>> = texts
        .iter()
        .map(|t| t.split(|c| !is_cjk(c)).filter(|r| r.chars().count() >= 2).map(|r| r.chars().take(60).collect()).collect())
        .collect();
    // 逐级加长：短的不够频繁，长的就不必数，省内存
    let mut out: HashMap<String, Vec<u32>> = HashMap::new();
    let mut last: HashSet<Vec<char>> = HashSet::new();
    let mut freq: Vec<HashMap<Vec<char>, Vec<u32>>> = vec![];
    for n in 2..=8usize {
        let mut m: HashMap<Vec<char>, Vec<u32>> = HashMap::new();
        for (d, rs) in runs.iter().enumerate() {
            for g in rs.iter().flat_map(|r| r.windows(n)) {
                if n > 2 && !(last.contains(&g[..n - 1]) && last.contains(&g[1..])) {
                    continue;
                }
                let v = m.entry(g.to_vec()).or_default();
                if v.last() != Some(&(d as u32)) {
                    v.push(d as u32);
                }
            }
        }
        m.retain(|_, v| v.len() >= min);
        if m.is_empty() {
            break;
        }
        last = m.keys().cloned().collect();
        freq.push(m);
    }
    // 边界：左右两侧要么是开头结尾，要么接过多种字
    let keep: HashSet<&Vec<char>> = freq.iter().flat_map(|m| m.keys()).collect();
    #[derive(Default)]
    struct Side {
        edge: usize,
        next: HashMap<char, usize>,
        all: usize,
    }
    impl Side {
        fn free(&self) -> bool {
            let top = self.next.values().max().copied().unwrap_or(0);
            self.all > 0 && (top as f64) < 0.7 * self.all as f64
        }
        fn add(&mut self, c: Option<&char>) {
            self.all += 1;
            match c {
                Some(c) => *self.next.entry(*c).or_default() += 1,
                None => self.edge += 1,
            }
        }
    }
    let mut sides: HashMap<&Vec<char>, (Side, Side)> = HashMap::new();
    for r in runs.iter().flatten() {
        for n in 2..=freq.len() + 1 {
            for (i, g) in r.windows(n).enumerate() {
                if let Some(k) = keep.get(&g.to_vec()) {
                    let s = sides.entry(*k).or_default();
                    s.0.add(i.checked_sub(1).and_then(|x| r.get(x)));
                    s.1.add(r.get(i + n));
                }
            }
        }
    }
    for m in &freq {
        for (g, v) in m {
            if sides.get(g).is_some_and(|(l, r)| l.free() && r.free()) {
                out.insert(g.iter().collect(), v.clone());
            }
        }
    }
    // 英文按单词算
    let mut en: HashMap<String, Vec<u32>> = HashMap::new();
    for (d, t) in texts.iter().enumerate() {
        for w in t.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| w.len() >= 3) {
            let v = en.entry(w.to_lowercase()).or_default();
            if v.last() != Some(&(d as u32)) {
                v.push(d as u32);
            }
        }
    }
    en.retain(|w, v| v.len() >= min && !EN_VAGUE.contains(&w.as_str()));
    out.extend(en);
    out
}

fn area_for(rules: &RulesFile, topic: &str) -> String {
    let find = |words: &[&str], area: &str| {
        (words.iter().any(|w| topic.to_lowercase().contains(w))).then(|| rules.areas.iter().find(|a| a.contains(area))).flatten().cloned()
    };
    find(&["项目", "工程", "试验", "实验", "课题", "project"], "项目")
        .or_else(|| find(&["文献", "论文", "标准", "手册", "教程", "课件", "讲座", "参考", "学习", "模板", "规范", "书籍"], "参考"))
        .or_else(|| find(&["合同", "发票", "财务", "报销", "采购", "行政", "人事", "考核", "会议", "制度", "通知", "招聘", "工资", "考勤"], "行政"))
        .or_else(|| find(&["基础数据", "公共", "字典", "底图", "主数据", "名录"], "公共"))
        .or_else(|| (!rules.fallback_area.is_empty()).then(|| rules.fallback_area.clone()))
        .or_else(|| rules.areas.first().cloned())
        .unwrap_or_default()
}

const MAX_FILES: usize = 40_000;
const MAX_TOPICS: usize = 40;

pub fn suggest(rules: &Rules, items: &[Item]) -> Hints {
    let all: Vec<&Item> = items.iter().filter(|i| !i.sens && !i.archived && (i.root != LIB || i.inbox)).collect();
    // 文件太多时均匀抽样
    let step = all.len().div_ceil(MAX_FILES).max(1);
    let files: Vec<&Item> = all.iter().step_by(step).copied().collect();
    let n = files.len();
    let min = 3.max(n / 200);
    let dirs: Vec<Vec<String>> = files
        .iter()
        .map(|i| {
            let mut v: Vec<&str> = i.rel.split('/').collect();
            v.pop();
            if i.root == LIB && !v.is_empty() {
                v.remove(0);
                if v.first().is_some_and(|s| s.starts_with(crate::intake::PREFIX)) {
                    v.remove(0);
                }
            }
            v.iter().map(|s| rules.dir_topic(s)).collect()
        })
        .collect();

    // ---- 自定义维度：同一类结尾、并列出现的名称
    let contents: Vec<String> = files.iter().map(|i| i.content.clone()).collect();
    let found = words(&contents, min.min(20));
    let mut cand: HashMap<String, HashSet<u32>> = HashMap::new();
    for (w, v) in &found {
        cand.entry(w.clone()).or_default().extend(v);
    }
    for (d, ds) in dirs.iter().enumerate() {
        for s in ds.iter().filter(|s| !s.is_empty()) {
            cand.entry(s.clone()).or_default().insert(d as u32);
        }
    }
    let mut groups: HashMap<&str, HashMap<String, HashSet<u32>>> = HashMap::new();
    for (w, v) in &cand {
        let len = w.chars().count();
        if !(2..=12).contains(&len) || NOT_SUBJECT.contains(&w.as_str()) || !w.chars().all(|c| is_cjk(c) || c.is_ascii_alphanumeric()) {
            continue;
        }
        if let Some((suf, label)) = SUFFIX.iter().find(|(s, _)| w.ends_with(s)) {
            let head = w.chars().count() - suf.chars().count();
            let generic = NOT_SUBJECT.iter().any(|x| w.ends_with(x) && x.chars().count() > suf.chars().count());
            if head >= 1 && !generic && (head >= 2 || suf.chars().count() >= 2) {
                groups.entry(label).or_default().insert(w.clone(), v.clone());
            }
        }
    }
    let mut subjects: Vec<SubjectHint> = groups
        .into_iter()
        .filter_map(|(label, m)| {
            // “的东山一场”这类多带了字的，留下更短的那个
            let mut values: Vec<(&String, &HashSet<u32>)> =
                m.iter().filter(|(w, _)| !m.keys().any(|x| x != *w && w.ends_with(x.as_str()))).collect();
            values.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
            let cover: HashSet<u32> = values.iter().flat_map(|v| v.1.iter().copied()).collect();
            (values.len() >= 2 && cover.len() >= 5.max(n / 20)).then(|| SubjectHint {
                label: label.into(),
                values: values.iter().take(200).map(|v| v.0.clone()).collect(),
                count: cover.len() * step,
            })
        })
        .collect();
    subjects.sort_by(|a, b| b.count.cmp(&a.count).then(a.label.cmp(&b.label)));
    subjects.truncate(4);
    let best: HashSet<&String> = subjects.iter().take(1).flat_map(|s| &s.values).collect();

    // ---- 主题：现有规则对不上的文件，先看文件夹名，再看文件名里的词
    let mut left: HashSet<usize> = (0..n).filter(|&d| files[d].basis != "rule").collect();
    let have: HashSet<&String> = rules.f.topics.iter().map(|t| &t.topic).collect();
    let mut topics: Vec<TopicHint> = vec![];
    let mut add = |topic: String, key: String, hit: Vec<usize>, from, left: &mut HashSet<usize>| {
        topics.push(TopicHint {
            area: area_for(&rules.f, &topic),
            keywords: vec![key],
            count: hit.len() * step,
            from,
            examples: hit.iter().take(3).map(|&d| files[d].name.clone()).collect(),
            topic,
        });
        for d in hit {
            left.remove(&d);
        }
    };
    let bad = |s: &str| s.is_empty() || have.contains(&s.to_string()) || best.iter().any(|b| b.contains(s) || s == b.as_str());
    // 每个文件取最靠上的有意义的文件夹；它若覆盖了大半文件，就往下一层
    let mut level: Vec<usize> = vec![0; n];
    for _ in 0..4 {
        let pick = |d: usize, from: usize| dirs[d].iter().enumerate().skip(from).find(|(_, s)| !bad(s)).map(|(k, _)| k);
        let mut c: HashMap<&String, Vec<usize>> = HashMap::new();
        for d in 0..n {
            if let Some(k) = pick(d, level[d]) {
                level[d] = k;
                c.entry(&dirs[d][k]).or_default().push(d);
            }
        }
        let mut again = false;
        for v in c.values().filter(|v| v.len() * 5 > n * 2) {
            let deeper: Vec<usize> = v.iter().copied().filter(|&d| pick(d, level[d] + 1).is_some()).collect();
            if deeper.len() * 2 > v.len() {
                deeper.iter().for_each(|&d| level[d] += 1);
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    let mut c: HashMap<String, Vec<usize>> = HashMap::new();
    for d in 0..n {
        if let Some(s) = dirs[d].get(level[d]).filter(|s| left.contains(&d) && !bad(s)) {
            c.entry(s.clone()).or_default().push(d);
        }
    }
    let mut c: Vec<_> = c.into_iter().filter(|(_, v)| v.len() >= min).collect();
    c.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    for (s, v) in c.into_iter().take(MAX_TOPICS / 2) {
        // 关键词要能在原文件夹名里原样找到
        let orig = files[v[0]].rel.split('/').any(|seg| seg.contains(&s));
        if orig {
            add(s.clone(), s, v, "dir", &mut left);
        }
    }
    // 先去掉已认出的并列对象，“南山路店库存盘点”只留“库存盘点”
    let bare: Vec<String> = contents
        .iter()
        .map(|t| best.iter().fold(t.clone(), |t, b| if t.contains(b.as_str()) { t.replace(b.as_str(), " ") } else { t }))
        .collect();
    let mut c: HashMap<String, HashSet<usize>> = HashMap::new();
    for (w, v) in &words(&bare, min) {
        let t = trim_vague(w);
        if vague(&t) && t.chars().any(is_cjk) || bad(&t) || t.chars().count() < 2 {
            continue;
        }
        c.entry(t).or_default().extend(v.iter().map(|&d| d as usize));
    }
    let mut count = 0;
    while count < MAX_TOPICS / 2 {
        // 每次选新覆盖文件最多的词；一样多时选更长、更具体的
        let next = c
            .iter()
            .map(|(w, v)| (v.iter().filter(|d| left.contains(d)).count(), w))
            .filter(|(k, _)| *k >= min)
            .max_by(|a, b| {
                let score = |x: &(usize, &String)| x.0 as f64 * (1.0 + 0.25 * x.1.chars().count().min(6) as f64);
                score(a).total_cmp(&score(b)).then(b.1.cmp(a.1))
            });
        let Some((_, w)) = next else { break };
        let w = w.clone();
        let mut hit: Vec<usize> = c.remove(&w).unwrap().into_iter().filter(|d| left.contains(d)).collect();
        hit.sort();
        add(w.clone(), w, hit, "word", &mut left);
        count += 1;
    }
    Hints { topics, subjects, total: all.len() }
}

/// 网页上编辑的部分规则。
#[derive(serde::Deserialize)]
pub struct Draft {
    pub topics: Vec<Topic>,
    pub subject_label: String,
    pub subject_values: Vec<String>,
    pub name_only_keywords: Vec<String>,
}

pub fn merge(old: &RulesFile, d: Draft) -> RulesFile {
    let clean = |v: Vec<String>| {
        let mut o: Vec<String> = vec![];
        for x in v.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()) {
            if !o.contains(&x) {
                o.push(x);
            }
        }
        o
    };
    let mut f = old.clone();
    f.topics = d
        .topics
        .into_iter()
        .map(|t| Topic { area: t.area.trim().into(), topic: t.topic.trim().into(), keywords: clean(t.keywords) })
        .filter(|t| !t.topic.is_empty() && !t.keywords.is_empty())
        .collect();
    for t in &f.topics {
        if !f.areas.contains(&t.area) {
            f.areas.push(t.area.clone());
        }
    }
    f.subject_values = clean(d.subject_values);
    f.subject_label = d.subject_label.trim().into();
    f.name_only_keywords = clean(d.name_only_keywords);
    f
}

#[derive(Serialize)]
pub struct Preview {
    pub total: usize,
    pub by_rule: usize,
    pub by_dir: usize,
    pub by_kind: usize,
    pub none: usize,
    pub no_time: usize,
    pub with_subject: usize,
    /// 与 topics 同序的命中数
    pub counts: Vec<usize>,
    pub samples: Vec<[String; 3]>,
}

pub fn preview(rules: &Rules, items: &[Item]) -> Preview {
    let mut p = Preview { total: 0, by_rule: 0, by_dir: 0, by_kind: 0, none: 0, no_time: 0, with_subject: 0, counts: vec![0; rules.f.topics.len()], samples: vec![] };
    let at: HashMap<(&str, &str), usize> = rules.f.topics.iter().enumerate().rev().map(|(n, t)| ((&*t.area, &*t.topic), n)).collect();
    let pool: Vec<&Item> = items.iter().filter(|i| !i.sens && (i.root != LIB || i.inbox)).collect();
    let step = (pool.len() / 8).max(1);
    for (n, i) in pool.iter().enumerate() {
        let x = rules.parse(&i.rel, i.root == LIB);
        p.total += 1;
        match x.basis {
            "rule" => p.by_rule += 1,
            "dir" => p.by_dir += 1,
            "kind" => p.by_kind += 1,
            _ => p.none += 1,
        }
        if x.basis == "rule" {
            if let Some(&k) = at.get(&(&*x.area, &*x.topic)) {
                p.counts[k] += 1;
            }
        }
        p.no_time += x.time.is_empty() as usize;
        p.with_subject += !x.subject.is_empty() as usize;
        if n % step == 0 && p.samples.len() < 8 {
            let v = if x.version.is_empty() { "v01" } else { &x.version };
            let ext = if i.ext.is_empty() { String::new() } else { format!(".{}", i.ext) };
            let c = if x.content.is_empty() { &x.topic } else { &x.content };
            let dir = [&*x.area, &*x.topic, &x.year()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("/");
            let name = if i.kind == "图片" { i.name.clone() } else { format!("{}{ext}", rules.compose(&x.time, &x.subject, c, v)) };
            p.samples.push([i.name.clone(), dir, name]);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::DEFAULT;

    fn items(rules: &Rules, names: Vec<String>) -> Vec<Item> {
        names
            .into_iter()
            .enumerate()
            .map(|(n, rel)| {
                let p = rules.parse(&rel, false);
                Item { id: n as i64, root: "D:/x".into(), name: rel.rsplit('/').next().unwrap().into(), content: p.content, basis: p.basis.into(), rel, ..Default::default() }
            })
            .collect()
    }

    fn check(names: Vec<String>, topics: &[&str], label: &str, values: &[&str]) -> f64 {
        let r = Rules::parse_toml(DEFAULT).unwrap();
        let v = items(&r, names);
        let h = suggest(&r, &v);
        let got: Vec<&str> = h.topics.iter().map(|t| &*t.topic).collect();
        for t in topics {
            assert!(got.contains(t), "缺少主题 {t}：{got:?}");
        }
        let s = h.subjects.first();
        assert_eq!(s.map_or("", |s| &s.label), label, "{:?}", h.subjects.iter().map(|s| (&s.label, &s.values)).collect::<Vec<_>>());
        for x in values {
            assert!(s.unwrap().values.iter().any(|v| v == x), "缺少 {x}：{:?}", s.unwrap().values);
        }
        // 采用建议后，大部分文件应能按规则归类
        let d = Draft {
            topics: h.topics.iter().map(|t| Topic { area: t.area.clone(), topic: t.topic.clone(), keywords: t.keywords.clone() }).chain(r.f.topics.clone()).collect(),
            subject_label: label.into(),
            subject_values: s.map(|s| s.values.clone()).unwrap_or_default(),
            name_only_keywords: r.f.name_only_keywords.clone(),
        };
        let p = preview(&Rules::new(merge(&r.f, d)).unwrap(), &v);
        p.by_rule as f64 / p.total as f64
    }

    #[test]
    fn retail() {
        let mut v = vec![];
        for (a, s) in ["南山路店", "人民路店", "滨江店"].iter().enumerate() {
            for m in 1..=12 {
                v.push(format!("报表/{}年/{s}{m}月销售日报汇总.xlsx", 2022 + a));
                v.push(format!("零散工作/2023年{m}月{s}库存盘点表.xlsx"));
                v.push(format!("零散工作/{s}会员活动方案{m}.pptx"));
            }
        }
        let r = check(v, &["报表", "库存盘点", "会员活动方案"], "门店", &["南山路店", "人民路店", "滨江店"]);
        assert!(r > 0.95, "{r}");
    }

    #[test]
    fn construction() {
        let mut v = vec![];
        for m in 1..=20 {
            v.push(format!("01、施工日志/2023-{:02}/{m}号楼施工日志.docx", m % 12 + 1));
            v.push(format!("02、图纸/结构图{m}.dwg"));
            v.push(format!("现场照片/IMG_{m}.jpg"));
            v.push(format!("新建文件夹/隐蔽工程验收单{m}.pdf"));
        }
        let r = check(v, &["施工日志", "图纸", "现场照片", "隐蔽工程验收单"], "", &[]);
        assert!(r > 0.95, "{r}");
    }

    #[test]
    fn english() {
        let mut v = vec![];
        for m in 1..=12 {
            v.push(format!("Marketing/2024-{m:02} Campaign Results.pptx"));
            v.push(format!("Downloads/payroll_2024{m:02}.xlsx"));
        }
        assert!(check(v, &["Marketing", "payroll"], "", &[]) > 0.95);
    }

    #[test]
    fn empty_and_tiny() {
        let r = Rules::parse_toml(DEFAULT).unwrap();
        assert!(suggest(&r, &[]).topics.is_empty());
        assert!(suggest(&r, &items(&r, vec!["a.xlsx".into()])).topics.is_empty());
    }
}
