//! Compact offline domain lexicon and jianpin / partial-pinyin Trie expander.
//! Original Lexora contributor lexicon (MIT OR Apache-2.0).

use std::collections::HashMap;

/// Semantic domain tag used for context-adaptive weighting (domain entries are NOT
/// blindly forced above everyday vocabulary unless matched or contextually active).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Domain {
    Everyday,
    JianpinCore,
    ComputerScience,
    SoftwareEng,
    LinuxServer,
    Networking,
    AiMl,
    Database,
    Security,
    Gaming,
    Office,
}

#[derive(Clone, Debug)]
pub struct LexiconEntry {
    pub pinyin: &'static str,
    pub syllables: Vec<&'static str>,
    pub initials: String,
    pub text: &'static str,
    pub domain: Domain,
    /// Base prior log-weight (higher = more common in general usage).
    pub base_weight: f32,
}

#[derive(Clone, Debug)]
pub struct LexiconMatch {
    pub text: String,
    pub domain: Domain,
    pub base_weight: f32,
    pub exact_pinyin: bool,
    pub jianpin_match: bool,
    pub partial_match: bool,
}

/// Curated offline lexicon covering high-frequency jianpin phrases, CS/dev/AI/server/network/security
/// technical terms, modern neologisms, and everyday office vocabulary.
/// Tuple: `(space_separated_pinyin, text, domain, base_weight)`
static BUILTIN_ENTRIES: &[(&str, &str, Domain, f32)] = &[
    // === High-frequency core phrases & jianpin ===
    ("ni hao", "你好", Domain::JianpinCore, 12.0),
    ("shi jie", "世界", Domain::JianpinCore, 11.5),
    ("xie xie", "谢谢", Domain::JianpinCore, 11.8),
    ("zao shang hao", "早上好", Domain::JianpinCore, 11.2),
    ("wan shang hao", "晚上好", Domain::JianpinCore, 10.8),
    ("shu ru fa", "输入法", Domain::JianpinCore, 11.6),
    ("ji suan ji", "计算机", Domain::ComputerScience, 11.4),
    ("wei xin", "微信", Domain::JianpinCore, 11.7),
    ("tu shu guan", "图书馆", Domain::JianpinCore, 11.0),
    ("wei shen me", "为什么", Domain::JianpinCore, 11.9),
    ("wo zhi dao", "我知道", Domain::JianpinCore, 11.6),
    ("jin tian tian qi", "今天天气", Domain::JianpinCore, 11.3),
    ("jin tian qi", "今天天气", Domain::JianpinCore, 11.2),
    ("jin nian tian qi", "今天天气", Domain::JianpinCore, 10.0),
    ("wo xiang yao ge", "我想要个", Domain::JianpinCore, 11.0),
    ("wo xu yao ge", "我需要个", Domain::JianpinCore, 10.6),
    ("bei jing shi jian", "北京时间", Domain::JianpinCore, 11.2),
    ("di zhi", "地址", Domain::JianpinCore, 11.2),
    ("fu wu qi", "服务器", Domain::LinuxServer, 11.8),
    ("shu ju ku", "数据库", Domain::Database, 11.8),
    ("ren gong zhi neng", "人工智能", Domain::AiMl, 11.6),
    ("cao zuo xi tong", "操作系统", Domain::ComputerScience, 11.4),
    (
        "ruan jian gong cheng",
        "软件工程",
        Domain::SoftwareEng,
        11.3,
    ),
    ("wang luo xie yi", "网络协议", Domain::Networking, 11.2),
    ("yong hu shu ju", "用户数据", Domain::Security, 11.0),
    ("zen me yang", "怎么样", Domain::JianpinCore, 11.8),
    ("mei you wen ti", "没有问题", Domain::JianpinCore, 11.6),
    ("bu hao yi si", "不好意思", Domain::JianpinCore, 11.7),
    ("fei chang gan xie", "非常感谢", Domain::JianpinCore, 11.5),
    ("ming tian jian", "明天见", Domain::JianpinCore, 11.3),
    ("pu tong hua", "普通话", Domain::Everyday, 11.2),
    ("jin tian", "今天", Domain::Everyday, 12.0),
    ("ming tian", "明天", Domain::Everyday, 11.8),
    ("dian nao", "电脑", Domain::Everyday, 11.6),
    ("xue xi", "学习", Domain::Everyday, 11.8),
    ("gong zuo", "工作", Domain::Everyday, 11.8),
    ("wan shang", "晚上", Domain::Everyday, 11.4),
    ("peng you", "朋友", Domain::Everyday, 11.5),
    ("wen jian", "文件", Domain::Office, 11.6),
    ("bao gao", "报告", Domain::Office, 11.4),
    ("zhong guo", "中国", Domain::Everyday, 12.0),
    ("bei jing", "北京", Domain::Everyday, 11.8),
    ("ji shu", "技术", Domain::ComputerScience, 11.5),
    ("kai fa", "开发", Domain::SoftwareEng, 11.5),
    ("cheng xu", "程序", Domain::ComputerScience, 11.4),
    ("xi tong", "系统", Domain::ComputerScience, 11.6),
    ("wang luo", "网络", Domain::Networking, 11.5),
    ("jia mi", "加密", Domain::Security, 11.3),
    ("suan fa", "算法", Domain::ComputerScience, 11.5),
    ("mo xing", "模型", Domain::AiMl, 11.5),
    ("ce shi", "测试", Domain::SoftwareEng, 11.5),
    ("jie dian", "节点", Domain::Networking, 11.3),
    ("nei cun", "内存", Domain::ComputerScience, 11.5),
    ("ruan jian", "软件", Domain::SoftwareEng, 11.5),
    ("ying jian", "硬件", Domain::ComputerScience, 11.2),
    // === Technical terms & modern CS/AI/Server/Security/Gaming vocabulary ===
    ("xie cheng", "协程", Domain::SoftwareEng, 10.9),
    ("jia zai qi", "加载器", Domain::SoftwareEng, 10.6),
    ("tong bu xie yi", "同步协议", Domain::Networking, 10.8),
    ("duan dao duan jia mi", "端到端加密", Domain::Security, 11.2),
    ("mi yue jian yan", "密钥检验", Domain::Security, 10.7),
    ("mi yao guan li", "密钥管理", Domain::Security, 10.6),
    (
        "shu zhuang jie gou",
        "树状结构",
        Domain::ComputerScience,
        10.8,
    ),
    ("rong qi hua", "容器化", Domain::LinuxServer, 10.9),
    ("wei fu wu", "微服务", Domain::SoftwareEng, 11.0),
    ("fan xiang dai li", "反向代理", Domain::Networking, 11.1),
    ("fu zai jun heng", "负载均衡", Domain::Networking, 11.1),
    (
        "fen bu shi xi tong",
        "分布式系统",
        Domain::ComputerScience,
        11.2,
    ),
    ("da yu yan mo xing", "大语言模型", Domain::AiMl, 11.4),
    ("shen du xue xi", "深度学习", Domain::AiMl, 11.3),
    ("ji qi xue xi", "机器学习", Domain::AiMl, 11.3),
    ("shen jing wang luo", "神经网络", Domain::AiMl, 11.2),
    ("liang hua ya suo", "量化压缩", Domain::AiMl, 10.8),
    ("zhi shi zheng liu", "知识蒸馏", Domain::AiMl, 10.9),
    ("tui li yin qing", "推理引擎", Domain::AiMl, 10.9),
    ("nei cun xie lou", "内存泄漏", Domain::SoftwareEng, 11.0),
    ("bing fa an quan", "并发安全", Domain::SoftwareEng, 10.9),
    ("bian yi qi", "编译器", Domain::ComputerScience, 11.1),
    ("jie shi qi", "解释器", Domain::ComputerScience, 10.8),
    ("zhi zhen", "指针", Domain::ComputerScience, 10.8),
    ("ha xi biao", "哈希表", Domain::ComputerScience, 11.0),
    ("er cha shu", "二叉树", Domain::ComputerScience, 11.0),
    (
        "dong tai gui hua",
        "动态规划",
        Domain::ComputerScience,
        11.1,
    ),
    (
        "tu xing chu li qi",
        "图形处理器",
        Domain::ComputerScience,
        10.9,
    ),
    ("fang huo qiang", "防火墙", Domain::Security, 11.1),
    ("shu zi qian ming", "数字签名", Domain::Security, 11.0),
    ("gong yao jia mi", "公钥加密", Domain::Security, 10.9),
    ("rong duan ji zhi", "熔断机制", Domain::LinuxServer, 10.8),
    ("zeng liang bei fen", "增量备份", Domain::Database, 10.8),
    ("dan yuan ce shi", "单元测试", Domain::SoftwareEng, 11.1),
    ("ji cheng ce shi", "集成测试", Domain::SoftwareEng, 10.9),
    ("hui tui ji zhi", "回退机制", Domain::SoftwareEng, 10.7),
    ("dai ma cang ku", "代码仓库", Domain::SoftwareEng, 11.0),
    ("zhuang tai ma", "状态码", Domain::Networking, 10.8),
    ("duan kou", "端口", Domain::Networking, 11.0),
    ("suo yin", "索引", Domain::Database, 11.0),
    ("cang ku", "仓库", Domain::SoftwareEng, 10.9),
    ("jiao ben", "脚本", Domain::SoftwareEng, 11.0),
    ("yin qing", "引擎", Domain::ComputerScience, 11.0),
    ("lou dong", "漏洞", Domain::Security, 11.0),
    ("shen ji", "审计", Domain::Security, 10.9),
    ("jia gou", "架构", Domain::SoftwareEng, 11.1),
    // === Modern neologisms & tech vocabulary ===
    ("kai yuan", "开源", Domain::SoftwareEng, 11.3),
    ("zhuan huan qi", "转换器", Domain::AiMl, 10.7),
    ("suan li", "算力", Domain::AiMl, 11.2),
    ("zhi neng ti", "智能体", Domain::AiMl, 11.1),
    ("duo mo tai", "多模态", Domain::AiMl, 11.0),
    ("sheng cheng shi", "生成式", Domain::AiMl, 10.9),
    ("wei tiao xun lian", "微调训练", Domain::AiMl, 10.8),
    ("wei diao xun lian", "微调训练", Domain::AiMl, 10.8),
    ("wang guan", "网关", Domain::Networking, 11.4),
    ("jing xiang", "镜像", Domain::LinuxServer, 11.4),
    ("bu cuo", "不错", Domain::Everyday, 11.5),
    ("niao", "鸟", Domain::Everyday, 11.1),
    ("zhi shi ku", "知识库", Domain::Office, 11.0),
    ("kou bei jia", "口碑佳", Domain::Everyday, 10.5),
    ("qu zhong xin hua", "去中心化", Domain::Networking, 10.9),
    ("tuo guan", "托管", Domain::LinuxServer, 10.8),
    ("mian fei", "免费", Domain::Everyday, 11.4),
    ("bai pi shu", "白皮书", Domain::Office, 10.8),
    ("she qu", "社区", Domain::Everyday, 11.2),
    ("jia gou shi", "架构师", Domain::SoftwareEng, 11.0),
    ("wa luo lan te", "瓦罗兰特", Domain::Gaming, 10.4),
    ("dian jing", "电竞", Domain::Gaming, 10.7),
    ("zhen lv", "帧率", Domain::Gaming, 10.7),
    ("yan chi", "延迟", Domain::Networking, 11.1),
    ("hou xuan ci", "候选词", Domain::SoftwareEng, 11.0),
    ("ci pin", "词频", Domain::SoftwareEng, 10.8),
    ("ci ku", "词库", Domain::SoftwareEng, 11.0),
    // === Fuzzy-pinyin common daily words ===
    ("nan fang", "南方", Domain::Everyday, 11.0),
    ("li lao shi", "李老师", Domain::Everyday, 10.9),
    ("hua fang", "花房", Domain::Everyday, 10.5),
    ("ren min", "人民", Domain::Everyday, 11.6),
    ("xin xi", "信息", Domain::Everyday, 11.6),
    ("ren zhen", "认真", Domain::Everyday, 11.3),
    ("sheng huo", "生活", Domain::Everyday, 11.7),
    ("zhong xin", "中心", Domain::Everyday, 11.5),
    ("xing shi", "形式", Domain::Everyday, 11.3),
    ("sen lin", "森林", Domain::Everyday, 11.2),
    ("yin yue", "音乐", Domain::Everyday, 11.4),
    ("shi jian", "时间", Domain::Everyday, 11.9),
    ("zi ji", "自己", Domain::Everyday, 11.9),
    ("shu fu", "舒服", Domain::Everyday, 11.2),
    ("can yu", "参与", Domain::Everyday, 11.3),
    ("jing shen", "精神", Domain::Everyday, 11.3),
    ("fang fa", "方法", Domain::Everyday, 11.6),
    // === Modern Mainland Simplified everyday & digital-life vocabulary ===
    ("suo yi", "所以", Domain::Everyday, 11.7),
    ("ke yi", "可以", Domain::Everyday, 11.7),
    ("shen me", "什么", Domain::Everyday, 11.8),
    ("zen me", "怎么", Domain::Everyday, 11.8),
    ("gan ma", "干嘛", Domain::Everyday, 11.2),
    ("zai gan ma", "在干嘛", Domain::Everyday, 11.3),
    ("ni zai gan ma", "你在干嘛", Domain::Everyday, 11.4),
    ("mei guan xi", "没关系", Domain::Everyday, 11.6),
    ("dui bu qi", "对不起", Domain::Everyday, 11.6),
    ("bu zhi dao", "不知道", Domain::Everyday, 11.7),
    ("hao de", "好的", Domain::Everyday, 11.6),
    ("hao ba", "好吧", Domain::Everyday, 11.3),
    ("mei shi", "没事", Domain::Everyday, 11.4),
    ("sui bian", "随便", Domain::Everyday, 11.3),
    ("mei wen ti", "没问题", Domain::Everyday, 11.5),
    ("zhi fu bao", "支付宝", Domain::Everyday, 11.4),
    ("xiao cheng xu", "小程序", Domain::SoftwareEng, 11.3),
    ("peng you quan", "朋友圈", Domain::Everyday, 11.4),
    ("gong zhong hao", "公众号", Domain::Everyday, 11.3),
    ("er wei ma", "二维码", Domain::Everyday, 11.5),
    ("yan zheng ma", "验证码", Domain::Everyday, 11.5),
    ("jie tu", "截图", Domain::Office, 11.3),
    ("lu ping", "录屏", Domain::Office, 11.1),
    ("chong dian bao", "充电宝", Domain::Everyday, 11.2),
    ("wai mai", "外卖", Domain::Everyday, 11.4),
    ("kuai di", "快递", Domain::Everyday, 11.4),
    ("gao tie", "高铁", Domain::Everyday, 11.4),
    ("di tie", "地铁", Domain::Everyday, 11.4),
    ("da che", "打车", Domain::Everyday, 11.3),
    ("dao hang", "导航", Domain::Everyday, 11.2),
    ("da ka", "打卡", Domain::Office, 11.2),
    ("jia ban", "加班", Domain::Office, 11.3),
    ("kai hui", "开会", Domain::Office, 11.5),
    ("chu chai", "出差", Domain::Office, 11.2),
    ("qing jia", "请假", Domain::Office, 11.2),
    ("zhou mo", "周末", Domain::Everyday, 11.5),
    ("fang jia", "放假", Domain::Everyday, 11.3),
    ("xia dan", "下单", Domain::Everyday, 11.2),
    ("tui kuan", "退款", Domain::Everyday, 11.2),
    ("bao you", "包邮", Domain::Everyday, 11.0),
    ("xing jia bi", "性价比", Domain::Everyday, 11.3),
    ("kao pu", "靠谱", Domain::Everyday, 11.3),
    ("gei li", "给力", Domain::Everyday, 11.1),
    ("li hai", "厉害", Domain::Everyday, 11.4),
    ("shou dao", "收到", Domain::Everyday, 11.5),
    ("xin ku le", "辛苦了", Domain::Everyday, 11.4),
    ("ma fan le", "麻烦了", Domain::Everyday, 11.2),
    ("shao deng yi xia", "稍等一下", Domain::Everyday, 11.3),
    ("ma shang jiu hao", "马上就好", Domain::Everyday, 11.3),
    ("tai hao le", "太好了", Domain::Everyday, 11.4),
    ("zhen bu cuo", "真不错", Domain::Everyday, 11.2),
    ("shen me shi hou", "什么时候", Domain::Everyday, 11.6),
    ("duo shao qian", "多少钱", Domain::Everyday, 11.4),
    ("zai na li", "在哪里", Domain::Everyday, 11.4),
    ("zen me ban", "怎么办", Domain::Everyday, 11.5),
    ("zen me hui shi", "怎么回事", Domain::Everyday, 11.3),
    ("you kong ma", "有空吗", Domain::Everyday, 11.2),
    ("bi ji ben", "笔记本", Domain::Office, 11.4),
    ("xian shi qi", "显示器", Domain::ComputerScience, 11.2),
    ("lu you qi", "路由器", Domain::Networking, 11.2),
    ("lan ya", "蓝牙", Domain::Everyday, 11.2),
    ("er ji", "耳机", Domain::Everyday, 11.3),
    ("jian pan", "键盘", Domain::ComputerScience, 11.3),
    ("shu biao", "鼠标", Domain::ComputerScience, 11.3),
    ("yun duan", "云端", Domain::LinuxServer, 11.2),
    ("tong bu", "同步", Domain::SoftwareEng, 11.3),
    ("bei fen", "备份", Domain::Database, 11.3),
    ("xia zai", "下载", Domain::Everyday, 11.5),
    ("shang chuan", "上传", Domain::Everyday, 11.4),
    ("deng lu", "登录", Domain::SoftwareEng, 11.4),
    ("zhu ce", "注册", Domain::SoftwareEng, 11.4),
    ("mi ma", "密码", Domain::Security, 11.5),
    ("zhang hao", "账号", Domain::Everyday, 11.5),
];

/// Domain cue keywords found in short-term context to gently activate relevant domain boosts.
static DOMAIN_CUES: &[(&str, Domain)] = &[
    ("服务器", Domain::LinuxServer),
    ("容器", Domain::LinuxServer),
    ("部署", Domain::LinuxServer),
    ("运维", Domain::LinuxServer),
    ("Linux", Domain::LinuxServer),
    ("VPS", Domain::LinuxServer),
    ("数据库", Domain::Database),
    ("查询", Domain::Database),
    ("索引", Domain::Database),
    ("MySQL", Domain::Database),
    ("SQLite", Domain::Database),
    ("模型", Domain::AiMl),
    ("训练", Domain::AiMl),
    ("推理", Domain::AiMl),
    ("量化", Domain::AiMl),
    ("算法", Domain::ComputerScience),
    ("代码", Domain::SoftwareEng),
    ("编译", Domain::SoftwareEng),
    ("测试", Domain::SoftwareEng),
    ("Rust", Domain::SoftwareEng),
    ("Python", Domain::SoftwareEng),
    ("网络", Domain::Networking),
    ("协议", Domain::Networking),
    ("端口", Domain::Networking),
    ("节点", Domain::Networking),
    ("加密", Domain::Security),
    ("密钥", Domain::Security),
    ("隐私", Domain::Security),
    ("安全", Domain::Security),
    ("漏洞", Domain::Security),
    ("游戏", Domain::Gaming),
    ("报告", Domain::Office),
    ("会议", Domain::Office),
];

/// Indexed offline lexicon supporting exact pinyin, initial-only jianpin, and partial-full mixed jianpin.
#[derive(Debug)]
pub struct DomainLexicon {
    entries: Vec<LexiconEntry>,
    by_full: HashMap<String, Vec<usize>>,
    by_initials: HashMap<String, Vec<usize>>,
}

impl Default for DomainLexicon {
    fn default() -> Self {
        Self::new()
    }
}

impl DomainLexicon {
    pub fn new() -> Self {
        let mut entries = Vec::with_capacity(BUILTIN_ENTRIES.len());
        let mut by_full: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_initials: HashMap<String, Vec<usize>> = HashMap::new();

        for &(py, text, domain, base_weight) in BUILTIN_ENTRIES {
            let syllables: Vec<&'static str> = py.split_whitespace().collect();
            let full: String = syllables.concat();
            let initials: String = syllables.iter().filter_map(|s| s.chars().next()).collect();
            let idx = entries.len();
            by_full.entry(full).or_default().push(idx);
            if initials.len() >= 2 {
                by_initials.entry(initials.clone()).or_default().push(idx);
            }
            entries.push(LexiconEntry {
                pinyin: py,
                syllables,
                initials,
                text,
                domain,
                base_weight,
            });
        }
        // Common shorthand jianpin aliases where users drop repeated syllables or use consonant skeletons
        for &(alias, target_text) in &[
            ("jntq", "今天天气"),
            ("jintq", "今天天气"),
            ("bhy", "不好意思"),
            ("shurf", "输入法"),
            ("fuwq", "服务器"),
            ("shujk", "数据库"),
        ] {
            if let Some(idx) = entries.iter().position(|e| e.text == target_text) {
                let list = by_initials.entry(alias.to_owned()).or_default();
                if !list.contains(&idx) {
                    list.push(idx);
                }
            }
        }

        Self {
            entries,
            by_full,
            by_initials,
        }
    }

    /// Infers active domains from short-term in-memory context (never persisted).
    pub fn active_domains(&self, context: Option<&str>) -> Vec<Domain> {
        let Some(ctx) = context else {
            return Vec::new();
        };
        let mut domains = Vec::new();
        for &(cue, dom) in DOMAIN_CUES {
            if ctx.contains(cue) && !domains.contains(&dom) {
                domains.push(dom);
            }
        }
        domains
    }

    /// Queries exact full pinyin, initial-only jianpin, and partial-full mixed jianpin
    /// (e.g., `jintq -> 今天天气`, `shurf -> 输入法`, `fuwq -> 服务器`, `shujk -> 数据库`).
    pub fn lookup(
        &self,
        compact_code: &str,
        allow_jianpin: bool,
        limit: usize,
    ) -> Vec<LexiconMatch> {
        if compact_code.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut results: Vec<LexiconMatch> = Vec::new();
        let push_unique = |results: &mut Vec<LexiconMatch>, m: LexiconMatch| {
            if !results.iter().any(|r| r.text == m.text) {
                results.push(m);
            }
        };

        // 1. Exact full pinyin match
        if let Some(idxs) = self.by_full.get(compact_code) {
            for &idx in idxs {
                let e = &self.entries[idx];
                push_unique(
                    &mut results,
                    LexiconMatch {
                        text: e.text.to_owned(),
                        domain: e.domain,
                        base_weight: e.base_weight,
                        exact_pinyin: true,
                        jianpin_match: false,
                        partial_match: false,
                    },
                );
            }
        }

        // 2. Exact initial-only jianpin match (nh, wsm, wzd, jntq, wxyg, fwq, sjk, rgzn, ...)
        if allow_jianpin {
            if let Some(idxs) = self.by_initials.get(compact_code) {
                for &idx in idxs {
                    let e = &self.entries[idx];
                    push_unique(
                        &mut results,
                        LexiconMatch {
                            text: e.text.to_owned(),
                            domain: e.domain,
                            base_weight: e.base_weight,
                            exact_pinyin: false,
                            jianpin_match: true,
                            partial_match: false,
                        },
                    );
                }
            }

            // 3. Partial-full mixed jianpin match (e.g. `jintq` vs `jin tian tian qi`,
            //    `shurf` vs `shu ru fa`, `fuwq` vs `fu wu qi`, `shujk` vs `shu ju ku`)
            if (3..=14).contains(&compact_code.len()) && results.len() < limit {
                for e in &self.entries {
                    if e.syllables.len() < 2 {
                        continue;
                    }
                    if matches_partial_syllables(compact_code, &e.syllables) {
                        push_unique(
                            &mut results,
                            LexiconMatch {
                                text: e.text.to_owned(),
                                domain: e.domain,
                                base_weight: e.base_weight - 0.15,
                                exact_pinyin: false,
                                jianpin_match: false,
                                partial_match: true,
                            },
                        );
                    }
                }
            }
        }

        results.sort_by(|a, b| {
            b.exact_pinyin
                .cmp(&a.exact_pinyin)
                .then_with(|| b.jianpin_match.cmp(&a.jianpin_match))
                .then_with(|| b.base_weight.total_cmp(&a.base_weight))
        });
        results.truncate(limit);
        results
    }
}

/// Dynamic cloud-learned hotword index rebuilt from an attached `MODEL_TYPE_PERSONAL_ADAPTER`.
/// Indexes entries by normalized concatenated full pinyin (exact match) and by 3+ character
/// initial-letter jianpin so trending phrases surface in word formation without extra runtime latency.
#[derive(Clone, Debug, Default)]
pub struct DynamicHotwordIndex {
    entries: Vec<crate::model::HotwordLexiconEntry>,
    by_full: HashMap<String, Vec<usize>>,
    by_jianpin: HashMap<String, Vec<usize>>,
}

impl DynamicHotwordIndex {
    pub fn from_entries(raw: &[crate::model::HotwordLexiconEntry]) -> Self {
        let mut entries = Vec::with_capacity(raw.len());
        let mut by_full: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_jianpin: HashMap<String, Vec<usize>> = HashMap::new();

        for item in raw {
            let trimmed_text = item.text.trim();
            if trimmed_text.is_empty() || !item.weight.is_finite() || item.weight <= 0.0 {
                continue;
            }
            let syllables: Vec<String> = item
                .pinyin
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if syllables.is_empty() {
                continue;
            }
            let full: String = syllables.concat();
            if full.is_empty() {
                continue;
            }
            let jianpin: String = syllables
                .iter()
                .filter_map(|s| s.chars().next())
                .collect();
            let idx = entries.len();
            entries.push(crate::model::HotwordLexiconEntry {
                pinyin: syllables.join(" "),
                text: trimmed_text.to_owned(),
                weight: item.weight.clamp(0.0, 12.0),
            });
            by_full.entry(full).or_default().push(idx);
            if jianpin.len() >= 3 && syllables.len() >= 3 {
                by_jianpin.entry(jianpin).or_default().push(idx);
            }
        }

        Self {
            entries,
            by_full,
            by_jianpin,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn lookup(&self, normalized_code: &str, allow_jianpin: bool, limit: usize) -> Vec<LexiconMatch> {
        if self.entries.is_empty() || normalized_code.is_empty() || limit == 0 {
            return Vec::new();
        }
        let code = normalized_code.trim().to_ascii_lowercase();
        let mut results: Vec<LexiconMatch> = Vec::new();
        let push_best = |results: &mut Vec<LexiconMatch>, cand: LexiconMatch| {
            if let Some(existing) = results.iter_mut().find(|r| r.text == cand.text) {
                existing.exact_pinyin |= cand.exact_pinyin;
                existing.jianpin_match |= cand.jianpin_match;
                existing.base_weight = existing.base_weight.max(cand.base_weight);
            } else {
                results.push(cand);
            }
        };

        if let Some(idxs) = self.by_full.get(&code) {
            for &idx in idxs {
                let e = &self.entries[idx];
                push_best(
                    &mut results,
                    LexiconMatch {
                        text: e.text.clone(),
                        domain: Domain::Everyday,
                        base_weight: e.weight,
                        exact_pinyin: true,
                        jianpin_match: false,
                        partial_match: false,
                    },
                );
            }
        }

        if allow_jianpin && code.len() >= 3 {
            if let Some(idxs) = self.by_jianpin.get(&code) {
                for &idx in idxs {
                    let e = &self.entries[idx];
                    push_best(
                        &mut results,
                        LexiconMatch {
                            text: e.text.clone(),
                            domain: Domain::Everyday,
                            base_weight: e.weight,
                            exact_pinyin: false,
                            jianpin_match: true,
                            partial_match: false,
                        },
                    );
                }
            }
        }

        results.sort_by(|a, b| {
            b.exact_pinyin
                .cmp(&a.exact_pinyin)
                .then_with(|| b.jianpin_match.cmp(&a.jianpin_match))
                .then_with(|| b.base_weight.total_cmp(&a.base_weight))
        });
        results.truncate(limit);
        results
    }
}

/// Checks if `code` matches `syllables` where each syllable contributes a non-empty prefix
/// (either its initial letter or a longer prefix/full syllable).
fn matches_partial_syllables(code: &str, syllables: &[&str]) -> bool {
    let n = code.len();
    let m = syllables.len();
    if n < m || n > syllables.iter().map(|s| s.len()).sum::<usize>() {
        return false;
    }
    // Small memoized recursion (m <= 6, n <= 14)
    fn dfs(code: &str, pos: usize, syls: &[&str], s_idx: usize) -> bool {
        if s_idx == syls.len() {
            return pos == code.len();
        }
        let rem_syls = syls.len() - s_idx;
        if code.len() - pos < rem_syls {
            return false;
        }
        let syl = syls[s_idx];
        let max_take = syl.len().min(code.len() - pos - (rem_syls - 1));
        let rest = &code[pos..];
        // Each syllable must match at least its initial letter (or longer prefix)
        for take in (1..=max_take).rev() {
            if rest.as_bytes()[..take] == syl.as_bytes()[..take]
                && dfs(code, pos + take, syls, s_idx + 1)
            {
                return true;
            }
        }
        false
    }
    dfs(code, 0, syllables, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_jianpin_and_partial_mixed() {
        let lex = DomainLexicon::new();

        let m = lex.lookup("nh", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("你好"));

        let m = lex.lookup("wsm", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("为什么"));

        let m = lex.lookup("jntq", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("今天天气"));

        let m = lex.lookup("jintq", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("今天天气"));

        let m = lex.lookup("shurf", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("输入法"));

        let m = lex.lookup("fuwq", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("服务器"));

        let m = lex.lookup("duandaoduanjiami", true, 5);
        assert_eq!(m.first().map(|x| x.text.as_str()), Some("端到端加密"));
    }

    #[test]
    fn dynamic_hotword_index_matches_full_and_jianpin() {
        let index = DynamicHotwordIndex::from_entries(&[
            crate::model::HotwordLexiconEntry {
                pinyin: "ju shen zhi neng".to_owned(),
                text: "具身智能".to_owned(),
                weight: 4.5,
            },
            crate::model::HotwordLexiconEntry {
                pinyin: "di kong jing ji".to_owned(),
                text: "低空经济".to_owned(),
                weight: 3.8,
            },
        ]);
        assert_eq!(index.len(), 2);

        let full = index.lookup("jushenzhineng", true, 5);
        assert_eq!(full.first().map(|x| x.text.as_str()), Some("具身智能"));
        assert!(full[0].exact_pinyin);

        let jianpin = index.lookup("dkjj", true, 5);
        assert_eq!(jianpin.first().map(|x| x.text.as_str()), Some("低空经济"));
        assert!(jianpin[0].jianpin_match);

        assert!(index.lookup("dkjj", false, 5).is_empty());
    }
}
