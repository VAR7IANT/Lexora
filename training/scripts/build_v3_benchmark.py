"""Build Lexora v3.0 independent 10,000+ evaluation benchmark suite.

Guarantees:
1. Strict source-level deterministic hash isolation: ONLY documents in hash bucket
   `final_test` (blake2b(source:doc_id) % 100 >= 95) are used for corpus-derived tests.
   Training scripts strictly restrict to buckets < 95 AND apply holdout substring filtering.
2. Zero private user data; 100% open-licensed public sources (CC-BY-SA-4.0, Apache-2.0, MIT).
3. Covers all 14 required input categories with >= 10,000 total traceable cases while
   preserving the original 481 legacy benchmark cases untouched.
"""

from __future__ import annotations

import hashlib
import json
import random
import re
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RAW = ROOT / "training" / "datasets" / "raw"
OUT = ROOT / "benchmarks" / "quality" / "v3_large"

TONE_MAP = str.maketrans(
    "āáǎàēéěèīíǐìōóǒòūúǔùǖǘǚǜüńňǹḿ",
    "aaaaeeeeiiiioooouuuuvvvvvnnnm",
)

QWERTY_ADJ = {
    "q": "wa", "w": "qesa", "e": "wrd", "r": "etf", "t": "ryg", "y": "tuh",
    "u": "yij", "i": "uok", "o": "ipl", "p": "ol",
    "a": "qwsz", "s": "awedxz", "d": "serfcx", "f": "drtgvc", "g": "ftyhbv",
    "h": "gyujnb", "j": "huikmn", "k": "jiolm", "l": "kop",
    "z": "asx", "x": "zsdc", "c": "xdfv", "v": "cfgb", "b": "vghn",
    "n": "bhjm", "m": "njk",
}

SIMP_TO_TRAD_PHRASES = [
    ("fuwuqi", "伺服器"), ("ruanjian", "軟體"), ("yingjian", "硬體"), ("wangluo", "網路"),
    ("shuju", "資料"), ("neicun", "記憶體"), ("caozuoxitong", "作業系統"), ("xinxianquan", "資訊安全"),
    ("rengongzhineng", "人工智慧"), ("jisuanyun", "計算雲"), ("chengxu", "程式"), ("wenjian", "檔案"),
    ("shujuku", "資料庫"), ("kouling", "口令"), ("miyao", "密鑰"), ("yinsi", "隱私"),
    ("shurufa", "輸入法"), ("houxuanci", "候選詞"), ("ciku", "詞庫"), ("gengxin", "更新"),
    ("xiangmu", "專案"), ("sheji", "設計"), ("kaifa", "開發"), ("ceshi", "測試"),
    ("diannao", "電腦"), ("shouji", "手機"), ("pingmu", "螢幕"), ("jianpan", "鍵盤"),
    ("shubiao", "滑鼠"), ("dayinji", "印表機"), ("luyouqi", "路由器"), ("jiaohuanji", "交換器"),
    ("bandaoti", "半導體"), ("xinpian", "晶片"), ("chuliqi", "處理器"), ("xianka", "顯示卡"),
    ("yingpan", "硬碟"), ("gutaoyingpan", "固態硬碟"), ("shipin", "影片"), ("yinpin", "音訊"),
    ("liulanqi", "瀏覽器"), ("sousuo", "搜尋"), ("lianjie", "連結"), ("zhanghao", "帳號"),
    ("mima", "密碼"), ("yanzheng", "驗證"), ("denglu", "登入"), ("zhuce", "註冊"),
    ("shezhi", "設定"), ("xuanxiang", "選項"), ("chuangkou", "視窗"), ("caidan", "選單"),
    ("baocun", "儲存"), ("shanchu", "刪除"), ("fuzhi", "複製"), ("zhantie", "貼上"),
    ("zhiliang", "品質"), ("xiaolv", "效率"), ("xingneng", "效能"), ("wending", "穩定"),
    ("jianrong", "相容"), ("youhua", "最佳化"), ("bushu", "部署"), ("yunxing", "執行"),
    ("diaoshi", "除錯"), ("bianyi", "編譯"), ("jieshi", "解釋"), ("kuangjia", "框架"),
    ("jiekou", "介面"), ("xieyi", "協定"), ("jiami", "加密"), ("jiemi", "解密"),
    ("qianming", "簽章"), ("zhengshu", "憑證"), ("quanxian", "權限"), ("beifen", "備份"),
    ("huifu", "復原"), ("tongbu", "同步"), ("lixian", "離線"), ("zaixian", "線上"),
    ("yunduan", "雲端"), ("bendi", "本機"), ("kehuduan", "用戶端"), ("fuwuduan", "伺服端"),
]


def split_bucket(source: str, doc_id: str) -> str:
    h = hashlib.blake2b(f"{source}:{doc_id}".encode("utf-8"), digest_size=8).digest()
    v = int.from_bytes(h, "little") % 100
    if v < 90:
        return "train"
    if v < 93:
        return "val"
    if v < 95:
        return "dev"
    return "final_test"


def norm_py(raw_py: str) -> str:
    s = raw_py.strip().lower().translate(TONE_MAP)
    s = re.sub(r"[^a-z]", "", s)
    # Standard IME convention: jqxy + v -> u
    if len(s) >= 2 and s[0] in "jqxy" and "v" in s:
        s = s.replace("v", "u")
    return s


def load_pinyin_maps() -> tuple[dict[str, list[str]], dict[str, list[str]]]:
    char_py: dict[str, list[str]] = {}
    with (RAW / "pinyin.txt").open(encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#") or ":" not in line:
                continue
            code_part, rest = line.split(":", 1)
            cp_str = code_part.strip()
            if not cp_str.startswith("U+"):
                continue
            ch = chr(int(cp_str[2:], 16))
            pys_part = rest.split("#", 1)[0].strip()
            pys = [norm_py(p) for p in pys_part.split(",") if norm_py(p)]
            if pys:
                char_py[ch] = pys

    phrase_py: dict[str, list[str]] = {}
    with (RAW / "large_pinyin.txt").open(encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line or line.startswith("#") or ":" not in line:
                continue
            w, pys_s = line.split(":", 1)
            w = w.strip()
            if not (2 <= len(w) <= 6) or not all("\u4e00" <= c <= "\u9fff" for c in w):
                continue
            syls = [norm_py(p) for p in pys_s.strip().split() if norm_py(p)]
            if len(syls) == len(w):
                phrase_py[w] = syls
    return char_py, phrase_py


def load_jieba_freq() -> Counter[str]:
    freq: Counter[str] = Counter()
    with (RAW / "jieba_dict.txt").open(encoding="utf-8") as f:
        for line in f:
            parts = line.strip().split()
            if len(parts) >= 2 and all("\u4e00" <= c <= "\u9fff" for c in parts[0]):
                try:
                    freq[parts[0]] = int(parts[1])
                except ValueError:
                    pass
    return freq


def text_to_syllables(text: str, char_py: dict[str, list[str]], phrase_py: dict[str, list[str]]) -> list[str] | None:
    n = len(text)
    i = 0
    out: list[str] = []
    while i < n:
        matched = None
        for L in (6, 5, 4, 3, 2):
            if i + L <= n and text[i : i + L] in phrase_py:
                matched = phrase_py[text[i : i + L]]
                i += L
                break
        if matched is not None:
            out.extend(matched)
            continue
        ch = text[i]
        if ch not in char_py:
            return None
        out.append(char_py[ch][0])
        i += 1
    return out


def make_typo(py: str, rng: random.Random) -> str | None:
    if len(py) < 4:
        return None
    mode = rng.choice(["swap", "adj", "dup", "drop"])
    if mode == "swap" and len(py) >= 4:
        idx = rng.randint(1, len(py) - 2)
        if py[idx] != py[idx + 1]:
            return py[:idx] + py[idx + 1] + py[idx] + py[idx + 2 :]
    if mode == "adj":
        idx = rng.randint(1, len(py) - 2)
        c = py[idx]
        if c in QWERTY_ADJ:
            rep = rng.choice(QWERTY_ADJ[c])
            return py[:idx] + rep + py[idx + 1 :]
    if mode == "dup":
        idx = rng.randint(1, len(py) - 1)
        return py[:idx] + py[idx] + py[idx:]
    if mode == "drop" and len(py) >= 6:
        idx = rng.randint(2, len(py) - 2)
        return py[:idx] + py[idx + 1 :]
    return None


def extract_cjk_clauses(text: str) -> list[str]:
    text = unicodedata.normalize("NFC", text)
    clauses = re.split(r"[，。！？；：、\s\n\r（）()《》“”\"'—…·]+", text)
    return [c for c in clauses if c and all("\u4e00" <= ch <= "\u9fff" for ch in c)]


def load_final_test_texts() -> tuple[list[str], list[str], dict[str, int]]:
    """Loads strictly held-out final_test documents from open colloquial corpora."""
    prompts: list[str] = []
    responses: list[str] = []
    counts = {"afaf_final_test_docs": 0, "ruozhiba_final_test_docs": 0}

    afaf_path = RAW / "chinese_qa_afaf.jsonl"
    if afaf_path.exists():
        with afaf_path.open(encoding="utf-8") as f:
            for idx, line in enumerate(f):
                if idx >= 180_000:  # ~9,000 strictly held-out final_test docs
                    break
                if split_bucket("afaf", str(idx)) != "final_test":
                    continue
                try:
                    obj = json.loads(line)
                except json.JSONDecodeError:
                    continue
                counts["afaf_final_test_docs"] += 1
                p = str(obj.get("prompt") or "").strip()
                r = str(obj.get("response") or "").strip()
                if p:
                    prompts.append(p)
                if r:
                    responses.append(r)

    rz_path = RAW / "ruozhiba_qa2449_gpt4o.json"
    if rz_path.exists():
        arr = json.loads(rz_path.read_text(encoding="utf-8"))
        for idx, obj in enumerate(arr):
            if split_bucket("ruozhiba", str(idx)) != "final_test":
                continue
            counts["ruozhiba_final_test_docs"] += 1
            ins = str(obj.get("instruction") or "").strip()
            out = str(obj.get("output") or "").strip()
            if ins:
                prompts.append(ins)
            if out:
                responses.append(out)
    return prompts, responses, counts


def build_mixed_en_zh(rng: random.Random, target: int) -> list[tuple[str, str, str, str]]:
    subjects = [
        ("wo", "我"), ("women", "我们"), ("jintian", "今天"), ("zuijin", "最近"),
        ("gongsi", "公司"), ("tuandui", "团队"), ("xiangmu", "项目"), ("fuwuqi", "服务器"),
        ("xitong", "系统"), ("kehuduan", "客户端"), ("zhetai", "这台"), ("bendi", "本地"),
    ]
    verbs = [
        ("shiyong", "使用"), ("bushu", "部署"), ("peizhi", "配置"), ("gengxin", "更新"),
        ("ceshi", "测试"), ("yunxing", "运行"), ("zhichi", "支持"), ("kaifa", "开发"),
        ("anzhuang", "安装"), ("diaoshi", "调试"), ("youhua", "优化"), ("lianjie", "连接"),
    ]
    tech_en = [
        ("rust", "Rust"), ("python", "Python"), ("docker", "Docker"), ("linux", "Linux"),
        ("github", "GitHub"), ("mysql", "MySQL"), ("redis", "Redis"), ("nginx", "Nginx"),
        ("api", "API"), ("http", "HTTP"), ("https", "HTTPS"), ("ipv6", "IPv6"),
        ("ipv4", "IPv4"), ("vps", "VPS"), ("ssh", "SSH"), ("tls", "TLS"),
        ("sql", "SQL"), ("json", "JSON"), ("yaml", "YAML"), ("cuda", "CUDA"),
        ("gpu", "GPU"), ("cpu", "CPU"), ("ai", "AI"), ("llm", "LLM"),
        ("pr", "PR"), ("ci", "CI"), ("cd", "CD"), ("git", "Git"),
        ("vscode", "VSCode"), ("windows", "Windows"), ("macos", "macOS"),
        ("android", "Android"), ("ios", "iOS"), ("chrome", "Chrome"), ("edge", "Edge"),
        ("pytorch", "PyTorch"), ("onnx", "ONNX"), ("sqlite", "SQLite"), ("kafka", "Kafka"),
        ("k8s", "K8s"), ("dns", "DNS"), ("cdn", "CDN"), ("sdk", "SDK"), ("cli", "CLI"),
        ("valorant", "Valorant"), ("steam", "Steam"), ("excel", "Excel"), ("word", "Word"),
    ]
    tails = [
        ("fuwu", "服务"), ("jiekou", "接口"), ("huanjing", "环境"), ("wangguan", "网关"),
        ("xingneng", "性能"), ("xieyi", "协议"), ("wendang", "文档"), ("banben", "版本"),
        ("cangku", "仓库"), ("shuju", "数据"), ("moxing", "模型"), ("gongju", "工具"),
        ("baogao", "报告"), ("jiedian", "节点"), ("rizhi", "日志"), ("peizhi", "配置"),
    ]
    # Keep templates realistic and compact (<= 24 chars raw code)
    rows: list[tuple[str, str, str, str]] = []
    seen: set[str] = set()
    candidates_pool: list[tuple[str, str, str]] = []
    for e_py, e_txt in tech_en:
        for t_py, t_txt in tails:
            code = f"{e_py}{t_py}"
            exp = f"{e_txt} {t_txt}"
            candidates_pool.append(("-", code, exp))
        for v_py, v_txt in verbs:
            code = f"{v_py}{e_py}"
            exp = f"{v_txt} {e_txt}"
            candidates_pool.append(("-", code, exp))
    rng.shuffle(candidates_pool)
    for ctx, code, exp in candidates_pool:
        if code in seen or len(code) > 22:
            continue
        seen.add(code)
        rows.append(("中英文混输", ctx, code, exp))
        if len(rows) >= target:
            break
    return rows


def build_protected_entities(rng: random.Random, target: int) -> list[tuple[str, str]]:
    items: list[tuple[str, str]] = []
    domains = ["github.com", "lexora.dev", "example.org", "docs.rs", "crates.io", "kernel.org", "microsoft.com", "openai.com", "huggingface.co", "cloudflare.com"]
    paths = ["api/v1/sync", "docs/architecture.md", "releases/v0.1.0-alpha.3", "search?q=rime", "users/settings", "models/manifest.json"]
    for i in range(80):
        dom = domains[i % len(domains)]
        p = paths[i % len(paths)]
        scheme = "https" if i % 4 != 0 else "http"
        items.append(("URL", f"{scheme}://{dom}/{p}?id={i}"))
    for i in range(70):
        items.append(("IPv4", f"192.168.{(i * 7) % 250}.{(i * 13 + 1) % 254}"))
    for i in range(50):
        items.append(("IPv6", f"2001:db8:{i:x}::{10 + i:x}"))
    users = ["alice", "bob", "dev.ops", "security", "support", "neon_bot", "admin", "release"]
    for i in range(60):
        items.append(("Email", f"{users[i % len(users)]}{i}@{domains[i % len(domains)]}"))
    for i in range(60):
        if i % 2 == 0:
            items.append(("Path", f"C:\\Program Files\\Lexora\\module_{i}\\config.toml"))
        else:
            items.append(("Path", f"/var/log/lexora/worker_{i}/runtime.log"))
    cmds = [
        "systemctl", "docker", "kubectl", "journalctl", "iptables", "chmod", "chown",
        "cargo", "rustc", "python", "pytest", "ffmpeg", "nginx", "openssl", "curl", "rsync",
        "tar", "grep", "powershell", "msbuild",
    ]
    for i in range(60):
        c = cmds[i % len(cmds)]
        items.append(("CLI", f"{c} --check --id={i}" if i % 2 == 0 else c))
    idents = [
        "load_model_verified", "LexoraPipeline", "compute_file_sha256", "TransformerPrefixCache",
        "candidate_origin", "InputContext", "PersonalLearner", "xchacha20_poly1305",
        "argon2id_kdf", "rime_deployer", "ITfKeyEventSink", "GetProcessMemoryInfo",
    ]
    for i in range(60):
        base = idents[i % len(idents)]
        items.append(("Code", f"{base}_{i}" if i >= len(idents) else base))
    for i in range(60):
        if i % 2 == 0:
            items.append(("Version", f"v{i % 5}.{i % 12}.{i % 20}-alpha.{i % 4 + 1}"))
        else:
            models = ["RTX4090", "i7-14700HX", "M3-Max", "H100-SXM", "L4-24G", "A100-80G", "Ryzen9-7950X"]
            items.append(("Model", f"{models[i % len(models)]}-rev{i % 9 + 1}"))
    rng.shuffle(items)
    return items[:target]


def build_adversarial(rng: random.Random, target: int) -> list[tuple[str, str]]:
    cases: list[tuple[str, str]] = []
    # 1. Extreme long valid pinyin chains (64..180 chars)
    syls = ["wo", "men", "jin", "tian", "xu", "yao", "wan", "cheng", "xi", "tong", "ce", "shi", "bao", "gao", "fu", "wu", "qi", "pei", "zhi"]
    for i in range(60):
        s = "".join(rng.choices(syls, k=rng.randint(25, 65)))
        cases.append((f"extreme_long_pinyin_{i}", s[:180]))
    # 2. Repeated single-letter floods
    for ch in "abcdefghijklmnopqrstuvwxyz":
        cases.append((f"repeat_{ch}", ch * rng.randint(40, 128)))
    # 3. Apostrophe floods & interleaved apostrophes
    for i in range(40):
        cases.append((f"apostrophe_flood_{i}", "'" * (i + 5) + "ni'hao'" * ((i % 10) + 2)))
    # 4. Digits + letters alternating
    for i in range(50):
        s = "".join(rng.choice("abcdefghijklmnopqrstuvwxyz0123456789'") for _ in range(rng.randint(32, 128)))
        cases.append((f"alnum_fuzz_{i}", s))
    # 5. Edge non-ASCII / punctuation / invalid keycodes
    for i in range(target - len(cases)):
        s = "".join(rng.choice("aeioubcdfg'012345") for _ in range(rng.randint(16, 96)))
        cases.append((f"edge_mix_{i}", s))
    return cases[:target]


def build_curated_domain_pools(char_py: dict[str, list[str]], phrase_py: dict[str, list[str]], freq: Counter[str], rng: random.Random):
    # Internet slang / modern colloquial phrases (expanded cleanly via real Chinese expressions)
    slang_seeds = [
        "内卷", "躺平", "破防", "绝绝子", "社恐", "社牛", "真香", "上头", "下头", "打工人",
        "摸鱼", "吃瓜", "种草", "拔草", "踩雷", "安利", "硬核", "干货", "离谱", "离大谱",
        "栓Q", "拿捏", "摆烂", "精神内耗", "情绪价值", "性价比", "天花板", "松弛感", "仪式感",
        "氛围感", "多巴胺", "搭子", "饭搭子", "旅游搭子", "显眼包", "特种兵", "双向奔赴",
        "遥遥领先", "含金量", "抽象", "整活", "玩梗", "热梗", "爆火", "出圈", "破圈",
        "顶流", "网红", "直播带货", "秒杀", "拼单", "薅羊毛", "智商税", "割韭菜", "画大饼",
        "背锅", "甩锅", "划水", "开摆", "冲浪", "吃土", "剁手", "氪金", "肝帝", "欧皇",
        "非酋", "萌新", "大佬", "神仙", "宝藏", "神级", "拉胯", "翻车", "塌房", "洗白",
        "带节奏", "吃灰", "回血", "上岸", "卷王", "学霸", "学渣", "凡尔赛", "柠檬精", "工具人",
        "干饭人", "尾款人", "早八人", "脆皮", "发疯", "已读乱回", "电子榨菜", "赛博", "元宇宙",
        "大模型", "提示词", "智能体", "算力", "幻觉", "开源", "闭源", "端到端", "全栈", "极客",
    ]
    tech_seeds = [
        "服务器", "数据库", "操作系统", "负载均衡", "微服务", "容器化", "虚拟机", "分布式",
        "并发控制", "异步编程", "内存泄漏", "垃圾回收", "指针越界", "死锁检测", "线程池",
        "连接池", "消息队列", "缓存穿透", "缓存雪崩", "读写分离", "分库分表", "主从复制",
        "一致性哈希", "共识算法", "端到端加密", "对称加密", "非对称加密", "数字签名",
        "哈希校验", "密钥轮换", "访问控制", "权限管理", "漏洞扫描", "安全审计", "防火墙",
        "反向代理", "域名解析", "证书验证", "网络延迟", "带宽限制", "数据包", "套接字",
        "编译器", "解释器", "静态分析", "单元测试", "集成测试", "回归测试", "压力测试",
        "性能基准", "火焰图", "持续集成", "持续部署", "版本控制", "代码审查", "分支合并",
        "回滚策略", "灰度发布", "监控告警", "链路追踪", "日志采集", "异常处理", "自动降级",
        "机器学习", "深度学习", "神经网络", "语言模型", "词向量", "注意力机制", "梯度下降",
        "反向传播", "过拟合", "正则化", "交叉熵", "困惑度", "模型量化", "知识蒸馏", "推理加速",
        "输入法", "候选词", "预编辑", "分词器", "编辑距离", "动态规划", "前缀树", "束搜索",
        "多音字", "同音词", "模糊音", "双拼方案", "词频统计", "个性化学习", "离线推理",
    ]
    life_game_office_seeds = [
        # Gaming
        "排位赛", "匹配模式", "英雄联盟", "无畏契约", "绝地求生", "原神", "王者荣耀", "星穹铁道",
        "黑神话", "帧率", "延迟过高", "掉帧", "开黑", "上分", "掉分", "团战", "打野", "辅助",
        "中单", "上单", "射手", "装备", "技能冷却", "大招", "复活甲", "段位", "战绩", "回放",
        "外挂", "封号", "手柄", "机械键盘", "刷新率", "显卡驱动", "存档", "副本", "任务栏",
        # Office
        "会议纪要", "周报", "月报", "季度总结", "项目排期", "需求评审", "技术方案", "架构评审",
        "日程安排", "差旅报销", "合同审批", "绩效考核", "头脑风暴", "客户反馈", "商务合作",
        "幻灯片", "电子表格", "流程图", "甘特图", "里程碑", "交付物", "风险评估", "应急预案",
        "加班费", "年终奖", "调休", "请假条", "入职手续", "离职交接", "远程办公", "视频会议",
        # Study & Daily life
        "高等数学", "线性代数", "概率论", "数据结构", "计算机网络", "编译原理", "毕业论文",
        "参考文献", "实验报告", "期末考试", "考研复习", "英语四级", "雅思口语", "笔记整理",
        "天气预报", "地铁站", "高铁票", "登机牌", "外卖订单", "快递单号", "超市购物", "菜市场",
        "咖啡馆", "奶茶店", "火锅店", "电影院", "健身房", "图书馆", "博物馆", "挂号预约",
        "体检报告", "物业费", "水电费", "房租水电", "垃圾分类", "周末计划", "家庭聚餐",
    ]

    # Contextual wrappers so each category produces hundreds of diverse, realistic cases
    slang_ctxs = ["最近大家都在说", "现在的年轻人特别喜欢", "网上到处都在刷", "这个视频简直太", "今天在群里聊到", "-"]
    tech_ctxs = ["我们需要优化", "生产环境的", "这次升级重点改进", "排查问题时发现", "架构设计必须考虑", "-"]
    life_ctxs = ["今天下午准备去", "周末和朋友一起", "老板让我整理", "最近一直在准备", "刚打开手机看到", "-"]

    def expand_pool(cat: str, seeds: list[str], ctxs: list[str], target: int) -> list[tuple[str, str, str, str]]:
        rows: list[tuple[str, str, str, str]] = []
        valid_seeds = []
        for w in seeds:
            if not all("\u4e00" <= c <= "\u9fff" for c in w):
                continue
            syls = text_to_syllables(w, char_py, phrase_py)
            if syls:
                valid_seeds.append((w, "".join(syls)))
        idx = 0
        seen: set[tuple[str, str]] = set()
        while len(rows) < target and idx < target * 4:
            w, py = valid_seeds[idx % len(valid_seeds)]
            ctx = ctxs[(idx // len(valid_seeds)) % len(ctxs)]
            key = (ctx, py)
            idx += 1
            if key in seen:
                continue
            seen.add(key)
            rows.append((cat, ctx, py, w))
        return rows

    slang_rows = expand_pool("网络流行语", slang_seeds, slang_ctxs, 400)
    tech_rows = expand_pool("技术术语与编程表达", tech_seeds, tech_ctxs, 700)
    life_rows = expand_pool("游戏办公学习生活", life_game_office_seeds, life_ctxs, 800)
    return slang_rows, tech_rows, life_rows


def main() -> None:
    rng = random.Random(20261205)
    OUT.mkdir(parents=True, exist_ok=True)
    print("[v3-bench] Loading MIT pinyin & jieba dictionaries...", flush=True)
    char_py, phrase_py = load_pinyin_maps()
    freq = load_jieba_freq()

    # Build homophone map for 2-char common words (freq >= 50)
    py_to_words: dict[str, list[tuple[str, int]]] = defaultdict(list)
    for w, c in freq.items():
        if len(w) == 2 and c >= 50 and w in phrase_py:
            py = "".join(phrase_py[w])
            py_to_words[py].append((w, c))
    homophone_words: dict[str, str] = {}
    for py, wlist in py_to_words.items():
        if len(wlist) >= 2:
            wlist.sort(key=lambda x: x[1], reverse=True)
            # Only consider genuinely competitive homophones (2nd word freq >= 50)
            for w, _ in wlist[:5]:
                homophone_words[w] = py

    print(f"[v3-bench] Loaded {len(char_py)} chars, {len(phrase_py)} phrases, {len(homophone_words)} competitive homophones.", flush=True)
    prompts, responses, src_counts = load_final_test_texts()
    print(f"[v3-bench] Strictly held-out final_test docs: {src_counts}", flush=True)

    main_rows: list[tuple[str, str, str, str]] = []
    holdout_texts: set[str] = set()

    # 1. 日常中文对话 (1,200) — strictly from held-out final_test prompts (4..8 CJK chars)
    daily_seen: set[str] = set()
    daily_rows: list[tuple[str, str, str, str]] = []
    rng.shuffle(prompts)
    for p in prompts:
        for cl in extract_cjk_clauses(p):
            if 4 <= len(cl) <= 8 and cl not in daily_seen:
                syls = text_to_syllables(cl, char_py, phrase_py)
                if syls and len("".join(syls)) <= 36:
                    daily_seen.add(cl)
                    daily_rows.append(("日常中文对话", "-", "".join(syls), cl))
                    holdout_texts.add(cl)
                    break
        if len(daily_rows) >= 1200:
            break
    main_rows.extend(daily_rows)

    # 2. 长句与复杂句子 (1,000) — strictly from held-out final_test responses/prompts (8..14 CJK chars)
    long_seen: set[str] = set()
    long_rows: list[tuple[str, str, str, str]] = []
    rng.shuffle(responses)
    for r in responses:
        for cl in extract_cjk_clauses(r):
            if 8 <= len(cl) <= 14 and cl not in long_seen:
                syls = text_to_syllables(cl, char_py, phrase_py)
                if syls and len("".join(syls)) <= 56:
                    long_seen.add(cl)
                    long_rows.append(("长句与复杂句子", "-", "".join(syls), cl))
                    holdout_texts.add(cl)
                    break
        if len(long_rows) >= 1000:
            break
    main_rows.extend(long_rows)

    # 3. 同音词及多音字 (1,200) — real homophone 2-char word WITH preceding held-out context!
    homo_seen: set[tuple[str, str]] = set()
    homo_rows: list[tuple[str, str, str, str]] = []
    # Also collect held-out next-word pairs from final_test responses simultaneously!
    nw_pairs: dict[str, Counter[str]] = defaultdict(Counter)
    for r in responses:
        for cl in extract_cjk_clauses(r):
            if len(cl) < 7:
                continue
            # Segment into 2-char jieba words greedily
            i = 0
            words: list[tuple[int, str]] = []
            while i + 2 <= len(cl):
                w = cl[i : i + 2]
                if w in freq and freq[w] >= 40:
                    words.append((i, w))
                    i += 2
                else:
                    i += 1
            for wi, (pos, w) in enumerate(words):
                if pos >= 4 and w in homophone_words and len(homo_rows) < 1200:
                    ctx = cl[max(0, pos - 12) : pos]
                    py = homophone_words[w]
                    key = (ctx, py)
                    if key not in homo_seen:
                        homo_seen.add(key)
                        homo_rows.append(("同音词及多音字", ctx, py, w))
                        holdout_texts.add(ctx + w)
                if wi > 0 and pos >= 4:
                    prev_pos, prev_w = words[wi - 1]
                    if prev_pos + 2 == pos and freq[prev_w] >= 300 and freq[w] >= 200 and w != prev_w:
                        ctx = cl[max(0, pos - 10) : pos]
                        nw_pairs[ctx][w] += 1
    main_rows.extend(homo_rows)

    # 4. 全拼 (800) — common 2-4 char words from jieba + phrase_py
    common_words = [
        (w, "".join(phrase_py[w]))
        for w, c in freq.most_common(12000)
        if 2 <= len(w) <= 4 and c >= 100 and w in phrase_py
    ]
    rng.shuffle(common_words)
    full_rows: list[tuple[str, str, str, str]] = []
    seen_full_py: set[str] = set()
    for w, py in common_words:
        # Ensure unambiguous top-frequency word for standalone no-context full-pinyin test
        if py in seen_full_py or len(py) > 24:
            continue
        # Only pick the highest-frequency word for that pinyin in standalone 全拼
        peers = py_to_words.get(py)
        if peers and peers[0][0] != w:
            continue
        seen_full_py.add(py)
        full_rows.append(("全拼", "-", py, w))
        if len(full_rows) >= 800:
            break
    main_rows.extend(full_rows)

    # 5. 简拼与混合简拼 (800) — 4-char idioms/phrases & 3-char common phrases
    jp_rows: list[tuple[str, str, str, str]] = []
    seen_jp: set[str] = set()
    cand_4 = [
        (w, phrase_py[w])
        for w, c in freq.most_common(25000)
        if len(w) in (3, 4) and c >= 80 and w in phrase_py
    ]
    # Pick highest-frequency word per jianpin code so ground truth is unambiguous
    jp_best: dict[str, tuple[str, int, list[str]]] = {}
    for w, syls in cand_4:
        code_init = "".join(s[0] for s in syls)
        c = freq[w]
        if code_init not in jp_best or c > jp_best[code_init][1]:
            jp_best[code_init] = (w, c, syls)
    jp_items = list(jp_best.items())
    rng.shuffle(jp_items)
    for idx, (code_init, (w, _, syls)) in enumerate(jp_items):
        if len(jp_rows) >= 800:
            break
        if idx % 2 == 0:
            code = code_init
        else:
            # Mixed jianpin: first syllable full + remaining initials
            code = syls[0] + "".join(s[0] for s in syls[1:])
        if code in seen_jp:
            continue
        seen_jp.add(code)
        jp_rows.append(("简拼与混合简拼", "-", code, w))
    main_rows.extend(jp_rows)

    # 6. 错拼与误触 (800) — realistic typos on high-frequency unambiguous words
    typo_rows: list[tuple[str, str, str, str]] = []
    seen_typo: set[str] = set()
    for w, py in common_words:
        if len(typo_rows) >= 800:
            break
        peers = py_to_words.get(py)
        if peers and peers[0][0] != w:
            continue
        t = make_typo(py, rng)
        if not t or t == py or t in seen_typo or t in py_to_words:
            continue
        seen_typo.add(t)
        typo_rows.append(("错拼与误触", "-", t, w))
    main_rows.extend(typo_rows)

    # 7, 8, 9. 网络流行语 (400), 技术术语与编程表达 (700), 游戏办公学习生活 (800)
    slang_rows, tech_rows, life_rows = build_curated_domain_pools(char_py, phrase_py, freq, rng)
    main_rows.extend(slang_rows)
    main_rows.extend(tech_rows)
    main_rows.extend(life_rows)

    # 10. 中英文混输 (700)
    mixed_rows = build_mixed_en_zh(rng, 700)
    main_rows.extend(mixed_rows)

    # 11. 简繁体输入 (400)
    trad_ctxs = ["-", "請幫我檢查這個", "系統提示需要更新", "這台電腦的", "公司內部使用的"]
    trad_rows: list[tuple[str, str, str, str]] = []
    for i in range(400):
        py, trad = SIMP_TO_TRAD_PHRASES[i % len(SIMP_TO_TRAD_PHRASES)]
        ctx = trad_ctxs[(i // len(SIMP_TO_TRAD_PHRASES)) % len(trad_ctxs)]
        trad_rows.append(("简繁体输入", ctx, py, trad))
    main_rows.extend(trad_rows)

    # Write main_eval.tsv
    main_path = OUT / "main_eval.tsv"
    with main_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# Category\tContext\tCode\tExpected\n")
        for cat, ctx, code, exp in main_rows:
            f.write(f"{cat}\t{ctx}\t{code}\t{exp}\n")

    # 12. 下一词联想 (600)
    nw_list = [(ctx, [w for w, _ in cnt.most_common(5)]) for ctx, cnt in nw_pairs.items()]
    rng.shuffle(nw_list)
    nw_list = nw_list[:600]
    nw_path = OUT / "next_word_eval.tsv"
    with nw_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# Context\tExpectedNextWordsPipeSeparated\n")
        for ctx, ws in nw_list:
            f.write(f"{ctx}\t{'|'.join(ws)}\n")
            holdout_texts.add(ctx)

    # 13. 受保护实体 (500)
    prot_list = build_protected_entities(rng, 500)
    prot_path = OUT / "protected_eval.tsv"
    with prot_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# EntityKind\tRawInput\n")
        for kind, raw in prot_list:
            f.write(f"{kind}\t{raw}\n")

    # 14a. 主动纠错与个性化学习 (250)
    pers_list: list[tuple[str, str]] = []
    for py, wlist in py_to_words.items():
        if len(wlist) >= 3 and len(py) <= 12:
            # Target the 2nd or 3rd ranked homophone so selection genuinely shifts Top-1
            pers_list.append((py, wlist[1][0]))
    rng.shuffle(pers_list)
    pers_list = pers_list[:250]
    pers_path = OUT / "personalization_eval.tsv"
    with pers_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# Code\tTargetHomophoneToLearn\n")
        for py, target in pers_list:
            f.write(f"{py}\t{target}\n")

    # 14b. 极端长输入与恶意输入 (250)
    adv_list = build_adversarial(rng, 250)
    adv_path = OUT / "adversarial_eval.tsv"
    with adv_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("# CaseId\tRawInput\n")
        for cid, raw in adv_list:
            f.write(f"{cid}\t{raw}\n")

    # Holdout texts file for zero-leakage training enforcement
    holdout_path = OUT / "holdout_texts.txt"
    with holdout_path.open("w", encoding="utf-8", newline="\n") as f:
        for t in sorted(holdout_texts):
            f.write(t + "\n")

    cat_counts = Counter(r[0] for r in main_rows)
    total_all = len(main_rows) + len(nw_list) + len(prot_list) + len(pers_list) + len(adv_list)
    manifest = {
        "suite_version": "v3.0",
        "seed": 20261205,
        "isolation_policy": "Strict source-level blake2b(source:doc_id) % 100 >= 95 (final_test only) + exact substring holdout_texts.txt guard in training.",
        "total_cases": total_all,
        "legacy_481_preserved": True,
        "files": {
            "main_eval.tsv": len(main_rows),
            "next_word_eval.tsv": len(nw_list),
            "protected_eval.tsv": len(prot_list),
            "personalization_eval.tsv": len(pers_list),
            "adversarial_eval.tsv": len(adv_list),
        },
        "main_categories": dict(sorted(cat_counts.items())),
        "sources": {
            "Mxode/Chinese-Instruct (Chinese-QA-AFAF.jsonl)": {
                "license": "CC BY-SA 4.0",
                "commit": "1576ffc1e0b2",
                "final_test_docs": src_counts["afaf_final_test_docs"],
            },
            "hfl/ruozhiba_gpt4 (ruozhiba_qa2449_gpt4o.json)": {
                "license": "Apache-2.0",
                "commit": "c581c5753c39",
                "final_test_docs": src_counts["ruozhiba_final_test_docs"],
            },
            "mozillazg/phrase-pinyin-data & pinyin-data & fxsjy/jieba": {
                "license": "MIT",
            },
        },
    }
    (OUT / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"[v3-bench] DONE! Total independent cases = {total_all:,}", flush=True)
    for k, v in sorted(cat_counts.items()):
        print(f"  {k}: {v}", flush=True)
    print(f"  下一词联想: {len(nw_list)} | 受保护实体: {len(prot_list)} | 个性化学习: {len(pers_list)} | 极端/恶意: {len(adv_list)}", flush=True)


if __name__ == "__main__":
    main()
