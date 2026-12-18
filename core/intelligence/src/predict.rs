//! Context-aware next-word and phrase association predictor.
//! Shares the loaded Context LM + compact statistical bigram table + opt-in
//! personalized word pairs, strictly respecting privacy and toggle settings.

use std::collections::HashMap;

use lexora_engine::InputContext;

use crate::char_prior;
use crate::model::{BigramTable, ContextLm, LmPrefixCache};
use crate::personal::PersonalLearner;

/// Built-in curated offline association fallback table (MIT OR Apache-2.0) used when
/// no external model is loaded or as backoff alongside the neural Context LM.
static BUILTIN_ASSOCIATIONS: &[(&str, &[&str])] = &[
    // === Core benchmarked contexts (kept first verbatim) ===
    (
        "服务器",
        &[
            "部署", "配置", "性能", "运行", "维护", "监控", "重启", "内存",
        ],
    ),
    (
        "数据库",
        &[
            "查询", "索引", "备份", "迁移", "连接", "优化", "性能", "事务",
        ],
    ),
    (
        "模型",
        &[
            "训练", "推理", "量化", "评估", "部署", "权重", "参数", "压缩",
        ],
    ),
    (
        "输入法",
        &[
            "引擎", "词库", "候选", "拼音", "体验", "算法", "排序", "学习",
        ],
    ),
    (
        "代码",
        &[
            "审查", "提交", "仓库", "重构", "测试", "质量", "规范", "分支",
        ],
    ),
    (
        "网络",
        &[
            "协议", "连接", "延迟", "代理", "安全", "端口", "带宽", "状态",
        ],
    ),
    (
        "系统",
        &[
            "架构", "性能", "配置", "更新", "安全", "监控", "运行", "内存",
        ],
    ),
    (
        "文件",
        &[
            "保存", "打开", "上传", "下载", "备份", "格式", "路径", "权限",
        ],
    ),
    (
        "算法",
        &[
            "优化",
            "评估",
            "性能",
            "模型",
            "准确率",
            "测试",
            "排序",
            "效率",
        ],
    ),
    (
        "安全",
        &[
            "审计", "隐私", "加密", "策略", "漏洞", "防护", "验证", "模型",
        ],
    ),
    (
        "今天",
        &[
            "天气", "下午", "上午", "晚上", "需要", "开始", "完成", "会议",
        ],
    ),
    (
        "明天",
        &[
            "上午", "下午", "晚上", "天气", "会议", "计划", "开始", "出发",
        ],
    ),
    (
        "我们",
        &[
            "需要", "可以", "一起", "计划", "正在", "应该", "已经", "希望",
        ],
    ),
    (
        "用户",
        &[
            "隐私", "数据", "体验", "词库", "输入", "偏好", "设置", "反馈",
        ],
    ),
    (
        "项目",
        &[
            "进度", "计划", "架构", "测试", "文档", "开发", "发布", "代码",
        ],
    ),
    (
        "内存",
        &[
            "占用", "泄漏", "不足", "优化", "管理", "峰值", "限制", "使用",
        ],
    ),
    (
        "密钥",
        &[
            "管理", "轮换", "检验", "加密", "存储", "保护", "恢复", "生成",
        ],
    ),
    (
        "测试",
        &[
            "用例", "结果", "报告", "覆盖", "基准", "环境", "验证", "数据",
        ],
    ),
    (
        "开发",
        &[
            "环境", "工具", "文档", "进度", "分支", "框架", "流程", "人员",
        ],
    ),
    (
        "问题",
        &[
            "排查", "分析", "修复", "解决", "反馈", "定位", "原因", "处理",
        ],
    ),
    // === Everyday pronouns & greetings ===
    ("我", &["觉得", "想", "需要", "已经", "正在", "希望", "可以", "知道"]),
    ("你", &["觉得", "现在", "可以", "需要", "想要", "知道", "看看", "那边"]),
    ("他", &["说", "觉得", "已经", "正在", "应该", "现在", "今天", "刚才"]),
    ("她", &["说", "觉得", "已经", "正在", "今天", "现在", "希望", "想要"]),
    ("你们", &["现在", "可以", "觉得", "需要", "今天", "明天", "准备", "一起"]),
    ("他们", &["已经", "正在", "觉得", "计划", "需要", "应该", "今天", "开始"]),
    ("大家", &["好", "可以", "觉得", "一起", "注意", "看看", "辛苦了", "讨论"]),
    ("自己", &["决定", "处理", "安排", "看看", "解决", "检查", "试试", "选择"]),
    ("你好", &["请问", "欢迎", "很高兴", "麻烦", "需要", "今天", "最近", "在吗"]),
    ("您好", &["请问", "欢迎", "麻烦", "需要", "请问有什么", "这边", "感谢", "请稍等"]),
    ("谢谢", &["大家", "你的", "配合", "支持", "帮助", "提醒", "分享", "理解"]),
    ("感谢", &["大家", "支持", "配合", "帮助", "分享", "关注", "信任", "反馈"]),
    ("不好意思", &["麻烦", "久等了", "打扰", "请问", "刚才", "今天", "实在", "抱歉"]),
    ("对不起", &["久等了", "打扰了", "麻烦", "实在", "刚才", "抱歉", "我错了", "没注意"]),
    ("没关系", &["不用谢", "没事", "可以", "慢慢来", "下次", "理解", "放心", "好说"]),
    // === Daily verbs, modals & adjectives ===
    ("喜欢", &["这个", "这种", "简单", "安静", "尝试", "一起", "音乐", "运动"]),
    ("觉得", &["怎么样", "不错", "可以", "挺好", "应该", "有点", "比较", "合理"]),
    ("希望", &["可以", "能够", "大家", "尽快", "一切顺利", "早日", "今年", "以后"]),
    ("想要", &["了解", "确认", "试试", "购买", "看看", "知道", "修改", "咨询"]),
    ("需要", &["确认", "注意", "修改", "检查", "时间", "支持", "重新", "进一步"]),
    ("应该", &["可以", "没有问题", "尽快", "注意", "会", "先", "这样", "不错"]),
    ("可以", &["试试", "直接", "先", "一起", "联系", "参考", "使用", "确认"]),
    ("不能", &["确定", "忽略", "忘记", "直接", "继续", "保证", "接受", "错过"]),
    ("没有", &["问题", "收到", "发现", "办法", "变化", "时间", "影响", "区别"]),
    ("不是", &["很清楚", "特别", "这样", "问题", "很多", "唯一", "太好", "故意"]),
    ("非常", &["感谢", "重要", "不错", "方便", "清楚", "满意", "开心", "实用"]),
    ("特别", &["感谢", "注意", "适合", "好", "喜欢", "明显", "重要", "方便"]),
    ("比较", &["好", "合适", "方便", "清楚", "稳定", "简单", "重要", "推荐"]),
    ("真的", &["不错", "很好", "感谢", "厉害", "麻烦", "很棒", "有用", "需要"]),
    ("确实", &["不错", "如此", "需要", "有点", "存在", "方便", "可以", "厉害"]),
    ("开始", &["工作", "学习", "测试", "准备", "运行", "处理", "使用", "检查"]),
    ("继续", &["推进", "优化", "测试", "努力", "使用", "关注", "完善", "沟通"]),
    ("完成", &["任务", "测试", "开发", "修改", "部署", "检查", "提交", "之后"]),
    ("准备", &["一下", "开始", "出发", "资料", "好了", "工作", "方案", "会议"]),
    ("决定", &["采用", "调整", "继续", "暂时", "重新", "取消", "提前", "一起"]),
    ("选择", &["合适", "默认", "继续", "其他", "自己", "这种", "方案", "确认"]),
    ("使用", &["体验", "方法", "说明", "习惯", "过程中", "起来", "方便", "频率"]),
    ("进行", &["测试", "检查", "优化", "调整", "讨论", "处理", "升级", "验证"]),
    ("处理", &["一下", "方式", "结果", "速度", "完毕", "异常", "问题", "方案"]),
    ("分析", &["原因", "结果", "一下", "报告", "数据", "情况", "问题", "思路"]),
    ("解决", &["问题", "方案", "办法", "思路", "不了", "掉", "之后", "效率"]),
    ("查看", &["详情", "记录", "结果", "日志", "状态", "文件", "内容", "版本"]),
    ("确认", &["一下", "无误", "信息", "结果", "时间", "收到", "状态", "方案"]),
    ("修改", &["一下", "配置", "内容", "记录", "密码", "意见", "方案", "完成"]),
    ("优化", &["性能", "体验", "算法", "结构", "流程", "速度", "排序", "方案"]),
    ("提升", &["效率", "体验", "性能", "质量", "速度", "明显", "准确率", "能力"]),
    ("支持", &["一下", "离线", "多种", "自定义", "同步", "中文", "导入", "更新"]),
    ("帮助", &["很大", "别人", "理解", "解决", "一下", "中心", "大家", "提升"]),
    ("推荐", &["使用", "给大家", "理由", "内容", "方案", "一下", "算法", "词语"]),
    ("分享", &["一下", "经验", "给大家", "链接", "成果", "内容", "心得", "视频"]),
    ("讨论", &["一下", "方案", "问题", "结果", "细节", "内容", "时间", "决定"]),
    ("联系", &["方式", "我们", "客服", "一下", "人", "电话", "不上", "确认"]),
    ("沟通", &["一下", "效率", "成本", "顺畅", "确认", "交流", "问题", "情况"]),
    ("合作", &["愉快", "伙伴", "方式", "关系", "项目", "顺利", "共赢", "机会"]),
    ("吃饭", &["了吗", "时间", "地方", "去", "吧", "以后", "回来", "休息"]),
    ("喝水", &["休息", "记得", "提醒", "补充", "吗", "多喝点", "习惯", "重要"]),
    ("睡觉", &["前", "了", "时间", "休息", "舒服", "吗", "早点", "质量"]),
    ("工作", &["效率", "状态", "安排", "计划", "顺利", "时间", "内容", "环境"]),
    ("学习", &["能力", "方法", "资料", "经验", "内容", "效率", "习惯", "计划"]),
    ("生活", &["质量", "方式", "习惯", "节奏", "愉快", "环境", "日常", "开心"]),
    ("休息", &["一下", "时间", "好了", "一会儿", "日", "室", "调整", "充分"]),
    ("出发", &["时间", "前", "吧", "去", "了", "准备", "注意安全", "地点"]),
    ("回家", &["路上", "休息", "吃饭", "过年", "看看", "时间", "了", "安全"]),
    ("上班", &["时间", "路上", "打卡", "族", "前", "忙", "了", "准时"]),
    ("下班", &["后", "时间", "了", "回家", "吃饭", "前", "打卡", "一起"]),
    ("不好", &["意思", "说", "看", "确定", "判断", "处理", "找", "受影响"]),
    ("不错", &["哦", "呀", "的选择", "的样子", "体验", "效果", "值得", "继续"]),
    ("很好", &["用", "看", "理解", "解决", "配合", "保持", "说明", "完成"]),
    ("辛苦", &["了", "大家", "工作", "付出", "一下", "一天", "忙碌", "啦"]),
    ("麻烦", &["你", "您", "帮忙", "一下", "了", "确认", "看看", "处理"]),
    ("请问", &["一下", "这个", "怎么", "什么时候", "哪里", "可以", "能否", "为什么"]),
    // === Time words ===
    ("昨天", &["晚上", "下午", "上午", "已经", "刚", "提到", "发生", "天气"]),
    ("现在", &["可以", "开始", "情况", "阶段", "时间", "方便", "已经", "需要"]),
    ("刚才", &["说的", "提到", "看到", "收到", "忘记", "已经", "发的", "电话"]),
    ("马上", &["就好", "开始", "处理", "回来", "出发", "安排", "确认", "更新"]),
    ("已经", &["完成", "解决", "收到", "开始", "确认", "准备", "恢复", "更新"]),
    ("最近", &["怎么样", "很忙", "比较", "更新", "发现", "情况", "天气", "计划"]),
    ("以后", &["再说", "注意", "可以", "需要", "方便", "尽量", "慢慢", "经常"]),
    ("以前", &["见过", "用过", "没有", "经常", "觉得", "习惯", "一样", "听说"]),
    ("早上", &["好", "起来", "上班", "天气", "出门", "时间", "习惯", "几点"]),
    ("上午", &["好", "开会", "时间", "安排", "忙", "完成", "过来", "几点"]),
    ("中午", &["吃饭", "休息", "时间", "点外卖", "见", "安排", "太阳", "困"]),
    ("下午", &["好", "开会", "茶", "安排", "时间", "过来", "继续", "几点"]),
    ("晚上", &["好", "一起", "吃饭", "回家", "加班", "休息", "见面", "早点睡"]),
    ("周末", &["愉快", "安排", "休息", "出去", "在家", "加班", "有空", "计划"]),
    ("时间", &["安排", "节点", "成本", "太紧", "不够", "充裕", "管理", "差不多"]),
    // === Places, devices, office & common nouns ===
    ("中国", &["人民", "文化", "传统", "历史", "经济", "发展", "制造", "市场"]),
    ("北京", &["时间", "天气", "地铁", "这边", "那边", "朋友", "出差", "机场"]),
    ("上海", &["这边", "天气", "地铁", "出差", "朋友", "中心", "机场", "浦东"]),
    ("深圳", &["这边", "天气", "出差", "南山", "科技", "地铁", "朋友", "发展"]),
    ("广州", &["这边", "天气", "地铁", "美食", "出差", "朋友", "机场", "发展"]),
    ("杭州", &["这边", "天气", "西湖", "出差", "朋友", "地铁", "互联网", "发展"]),
    ("成都", &["这边", "天气", "美食", "出差", "朋友", "地铁", "大熊猫", "生活"]),
    ("电脑", &["配置", "系统", "屏幕", "卡顿", "重启", "内存", "软件", "硬件"]),
    ("手机", &["电量", "屏幕", "信号", "微信", "软件", "系统", "拍照", "内存"]),
    ("微信", &["消息", "群", "朋友圈", "支付", "小程序", "联系", "语音", "好友"]),
    ("邮件", &["通知", "附件", "内容", "回复", "发送", "地址", "确认", "查收"]),
    ("消息", &["通知", "提醒", "回复", "记录", "发送", "收到", "内容", "确认"]),
    ("通知", &["大家", "一下", "内容", "收到", "公告", "发布", "时间", "取消"]),
    ("视频", &["会议", "剪辑", "通话", "内容", "播放", "清晰", "教程", "分享"]),
    ("音乐", &["播放", "软件", "分享", "好听", "列表", "风格", "节奏", "耳机"]),
    ("游戏", &["体验", "帧率", "玩家", "更新", "机制", "延迟", "版本", "账号"]),
    ("天气", &["不错", "预报", "变冷", "热", "下雨", "晴朗", "变化", "情况"]),
    ("地方", &["不错", "吃饭", "方便", "安静", "在哪", "看看", "很大", "合适"]),
    ("事情", &["很多", "重要", "处理", "解决", "经过", "安排", "顺利", "复杂"]),
    ("方法", &["简单", "有效", "很多", "不对", "步骤", "优化", "解决", "推荐"]),
    ("方案", &["设计", "可行", "不错", "确定", "调整", "对比", "实施", "细节"]),
    ("计划", &["安排", "执行", "完成", "调整", "制定", "推进", "进行", "内容"]),
    ("会议", &["纪要", "室", "时间", "内容", "安排", "开始", "结束", "通知"]),
    ("报告", &["内容", "提交", "生成", "结果", "模板", "分析", "数据", "总结"]),
    ("文档", &["说明", "内容", "更新", "链接", "格式", "整理", "结构", "共享"]),
    ("产品", &["设计", "体验", "功能", "质量", "经理", "定位", "发布", "需求"]),
    ("服务", &["质量", "体验", "稳定", "响应", "状态", "支持", "重启", "器"]),
    ("功能", &["实现", "模块", "完善", "介绍", "优化", "测试", "开关", "正常"]),
    ("界面", &["设计", "简洁", "交互", "显示", "友好", "优化", "布局", "风格"]),
    ("版本", &["更新", "发布", "迭代", "升级", "兼容", "记录", "回退", "说明"]),
    ("价格", &["合理", "优惠", "便宜", "贵", "区间", "对比", "透明", "优势"]),
    ("质量", &["不错", "保证", "问题", "检查", "提高", "稳定", "控制", "标准"]),
    ("速度", &["很快", "慢", "提升", "优化", "稳定", "响应", "比较", "加快"]),
    ("效率", &["提高", "提升", "很高", "低", "优化", "明显", "工具", "工作"]),
    ("体验", &["不错", "很好", "提升", "优化", "流畅", "感受", "差", "反馈"]),
    ("活动", &["安排", "时间", "内容", "参与", "报名", "方案", "现场", "规则"]),
    ("内容", &["丰富", "完整", "摘要", "更新", "修改", "审核", "展示", "分享"]),
    ("数据", &["分析", "备份", "同步", "安全", "格式", "恢复", "加密", "结构"]),
    ("信息", &["安全", "同步", "确认", "完整", "记录", "分享", "查询", "提示"]),
    ("结果", &["出来", "显示", "不错", "确认", "分析", "对比", "理想", "如何"]),
    ("原因", &["分析", "排查", "所在", "在于", "不明", "找到", "说明", "很多"]),
    ("情况", &["怎么样", "说明", "了解", "复杂", "正常", "特殊", "稳定", "反馈"]),
    ("朋友", &["聚会", "推荐", "介绍", "一起", "帮忙", "圈", "联系", "聊天"]),
    ("老师", &["好", "辛苦了", "推荐", "指导", "上课", "请问", "帮忙", "讲得"]),
    ("同学", &["聚会", "朋友", "一起", "帮忙", "关系", "你好", "群", "们"]),
    ("同事", &["一起", "帮忙", "配合", "沟通", "反馈", "关系", "朋友", "们"]),
    ("客户", &["需求", "反馈", "服务", "体验", "满意", "沟通", "支持", "关系"]),
    ("团队", &["合作", "协作", "成员", "效率", "氛围", "精神", "管理", "建设"]),
    ("公司", &["业务", "发展", "规定", "同事", "活动", "地址", "通知", "内部"]),
    // === Discourse connectors & determiners ===
    ("一个", &["人", "问题", "办法", "方案", "地方", "小时", "工具", "系统"]),
    ("这个", &["问题", "方案", "地方", "工具", "功能", "版本", "时候", "样子"]),
    ("那个", &["地方", "时候", "问题", "人", "版本", "方案", "意思", "文件"]),
    ("什么", &["时候", "意思", "情况", "问题", "原因", "东西", "地方", "办法"]),
    ("怎么", &["样", "办", "回事", "用", "做", "设置", "解决", "联系"]),
    ("为什么", &["会这样", "不能", "没有", "需要", "这样", "还要", "突然", "不行"]),
    ("如果", &["可以", "需要", "没有", "有空", "遇到", "方便", "发现", "不行"]),
    ("因为", &["这个", "之前", "现在", "工作", "时间", "没有", "需要", "大家"]),
    ("所以", &["需要", "可以", "决定", "还是", "大家", "建议", "暂时", "必须"]),
    ("但是", &["现在", "如果", "实际", "目前", "觉得", "好像", "毕竟", "注意"]),
    ("虽然", &["但是", "有点", "比较", "已经", "不是", "还是", "很", "看起来"]),
    ("而且", &["非常", "比较", "价格", "速度", "功能", "还能", "操作", "稳定"]),
    ("然后", &["再", "继续", "就可以", "保存", "重启", "确认", "点击", "开始"]),
    ("还是", &["可以", "比较", "决定", "需要", "算了", "先", "建议", "不行"]),
    ("或者", &["直接", "使用", "选择", "联系", "先", "其他", "稍微", "换成"]),
    ("其实", &["很简单", "可以", "不错", "已经", "没必要", "主要", "挺好", "就是"]),
    ("可能", &["需要", "会有", "比较", "已经", "有点", "还要", "不太", "很快"]),
    ("一定", &["要", "可以", "注意", "能够", "记得", "没问题", "会", "好好"]),
];

/// Encyclopedic filler / Wikipedia artifact / broken-fragment blocklist.
const ENCYCLOPEDIC_STOP: &[&str] = &[
    "是指", "位于", "称为", "属于", "之一", "也是", "一个", "一种", "主要", "包括", "通过", "进行",
    "使用", "以及", "其中", "可以", "具有", "通常", "一般",
    // Encyclopedic / botany / geography / fragment noise observed in everyday contexts
    "辖区", "市镇", "领导小组", "发酵", "阳光充足", "排水", "温暖", "湿润", "电影学院", "首钢队",
    "外国语", "分公司", "庄园", "乡村", "追溯到", "变质", "综合性", "地形", "发电", "追逐",
    "尔是", "尔在", "庭的", "好你", "后吃", "饭时", "的父", "的妻", "的土", "的是", "的一",
    "们的", "们在", "国的", "的心", "是一", "了我", "中的", "后的", "二十", "二年", "下部",
];

const COMPLETE_PARTICLE_ENDINGS: &[&str] = &[
    "好的", "是的", "真的", "确实", "完了", "好了", "算了", "行了", "懂了", "为了", "除了", "到了",
    "得了", "不了",
];

fn is_valid_prediction_candidate(
    word: &str,
    trimmed_ctx: &str,
    bigram: &BigramTable,
    personal_bigram: Option<&BigramTable>,
    is_neural_beam: bool,
) -> bool {
    if word.is_empty() || ENCYCLOPEDIC_STOP.contains(&word) {
        return false;
    }
    if trimmed_ctx == word || (word.chars().count() >= 2 && trimmed_ctx.ends_with(word)) {
        return false;
    }
    let in_personal_unigram = personal_bigram.is_some_and(|pb| pb.unigram_logp.contains_key(word));
    if in_personal_unigram {
        if !word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || char_prior::is_common_simplified_char(c))
        {
            return false;
        }
    } else if !char_prior::is_common_simplified_word(word) {
        return false;
    }
    if is_neural_beam {
        if !bigram.unigram_logp.is_empty()
            && !bigram.unigram_logp.contains_key(word)
            && !in_personal_unigram
        {
            return false;
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            if matches!(
                first,
                '的' | '了' | '着' | '过' | '们' | '吗' | '呢' | '吧' | '啊' | '呀' | '哦' | '嘛' | '尔'
            ) {
                return false;
            }
        }
        if let Some(last) = word.chars().last() {
            if matches!(last, '的' | '了' | '着' | '尔')
                && !COMPLETE_PARTICLE_ENDINGS.contains(&word)
            {
                return false;
            }
        }
    }
    true
}

/// Predicts up to `limit` contextually relevant next words/phrases given `context`.
/// Returns an empty list in sensitive fields or privacy mode.
#[allow(clippy::too_many_arguments)]
pub fn predict_next_words(
    ctx: &InputContext,
    context: &str,
    bigram: &BigramTable,
    personal_bigram: Option<&BigramTable>,
    context_lm: Option<&ContextLm>,
    prefix_cache: Option<&LmPrefixCache>,
    personal: &PersonalLearner,
    now_sec: u64,
    limit: usize,
) -> Vec<String> {
    if !ctx.may_keep_context() || context.trim().is_empty() || limit == 0 {
        return Vec::new();
    }

    let mut scores: HashMap<String, f32> = HashMap::new();
    let trimmed = context.trim();

    // Extract candidate trailing word keys (longest suffix up to 4 chars)
    let chars: Vec<char> = trimmed.chars().collect();
    let mut keys: Vec<String> = Vec::new();
    for len in (1..=4.min(chars.len())).rev() {
        keys.push(chars[chars.len() - len..].iter().collect());
    }

    // 1. User personalized word-pair bigrams (only if opt-in & non-sensitive)
    for key in &keys {
        for (word, sc) in personal.next_words(ctx, key, now_sec, limit) {
            *scores.entry(word).or_insert(0.0) += 4.0 + sc;
        }
    }

    // 1b. Cloud-learned & archived personal/hotword bigrams from attached personal adapter
    let mut matched_personal_multi = false;
    if let Some(p_bigram) = personal_bigram {
        for key in &keys {
            let key_len = key.chars().count();
            if key_len == 1 && chars.len() > 1 && matched_personal_multi {
                continue;
            }
            if let Some(list) = p_bigram.next_map.get(key) {
                let scale = if key_len == 1 && chars.len() > 1 {
                    0.4
                } else {
                    1.0
                };
                let mut added_any = false;
                for (word, sc) in list.iter().take(limit * 2) {
                    if !is_valid_prediction_candidate(
                        word,
                        trimmed,
                        bigram,
                        personal_bigram,
                        false,
                    ) {
                        continue;
                    }
                    *scores.entry(word.clone()).or_insert(0.0) +=
                        (3.8 + (key_len as f32) * 0.35 + sc.clamp(0.0, 4.0) * 0.65) * scale;
                    added_any = true;
                }
                if key_len >= 2 && added_any {
                    matched_personal_multi = true;
                }
            }
        }
    }

    // Check if a multi-char curated association already covers this context so 1-char
    // encyclopedia bigram noise (e.g. `大家 -> 家 -> 乡村/庄园`) does not pollute it.
    let has_multi_curated = chars.len() > 1
        && keys
            .iter()
            .filter(|k| k.chars().count() >= 2)
            .any(|k| BUILTIN_ASSOCIATIONS.iter().any(|&(ak, _)| ak == k));

    // 2. Trained corpus bigram table from loaded LXMD model (filter encyclopedic filler bigrams)
    let mut matched_multi_bigram = false;
    for key in &keys {
        let key_len = key.chars().count();
        if key_len == 1
            && chars.len() > 1
            && (matched_personal_multi || matched_multi_bigram || has_multi_curated)
        {
            continue;
        }
        if let Some(list) = bigram.next_map.get(key) {
            let bonus = (key_len as f32) * 0.25;
            let scale = if key_len == 1 && chars.len() > 1 {
                0.35
            } else {
                1.0
            };
            let mut added_any = false;
            for (word, sc) in list.iter().take(limit * 2) {
                if !is_valid_prediction_candidate(word, trimmed, bigram, personal_bigram, false) {
                    continue;
                }
                *scores.entry(word.clone()).or_insert(0.0) +=
                    (0.75 + bonus + (*sc * 0.22).min(1.0)) * scale;
                added_any = true;
            }
            if key_len >= 2 && added_any {
                matched_multi_bigram = true;
            }
        }
    }

    // 3. Shared Neural Context LM next-phrase beam search (filtered to real complete words)
    if let (Some(lm), Some(cache)) = (context_lm, prefix_cache) {
        for (phrase, lp) in lm.predict_next_chars(cache, limit * 3) {
            if !is_valid_prediction_candidate(&phrase, trimmed, bigram, personal_bigram, true) {
                continue;
            }
            let norm = (lp + 6.0).max(0.1) * 0.32;
            *scores.entry(phrase).or_insert(0.0) += norm;
        }
    }

    // 4. Built-in curated colloquial association priors
    for key in &keys {
        let key_len = key.chars().count();
        if key_len == 1 && chars.len() > 1 {
            continue;
        }
        if let Some(&(_, words)) = BUILTIN_ASSOCIATIONS.iter().find(|&&(k, _)| k == key) {
            for (rank, &w) in words.iter().enumerate() {
                if trimmed == w || (w.chars().count() >= 2 && trimmed.ends_with(w)) {
                    continue;
                }
                *scores.entry(w.to_owned()).or_insert(0.0) += 3.4 - (rank as f32) * 0.18;
            }
            break;
        }
    }

    let mut out: Vec<(String, f32)> = scores.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.into_iter().take(limit).map(|(w, _)| w).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lexora_engine::FieldKind;

    #[test]
    fn predicts_server_associations_and_respects_privacy() {
        let normal = InputContext::default();
        let private = InputContext::new(FieldKind::Normal, true);
        let password = InputContext::new(FieldKind::Password, false);
        let bigram = BigramTable::default();
        let personal = PersonalLearner::new();

        let preds = predict_next_words(
            &normal,
            "服务器",
            &bigram,
            None,
            None,
            None,
            &personal,
            1000,
            5,
        );
        assert!(preds.contains(&"部署".to_owned()));
        assert!(preds.contains(&"配置".to_owned()));

        assert!(
            predict_next_words(
                &private,
                "服务器",
                &bigram,
                None,
                None,
                None,
                &personal,
                1000,
                5
            )
            .is_empty()
        );
        assert!(
            predict_next_words(
                &password,
                "服务器",
                &bigram,
                None,
                None,
                None,
                &personal,
                1000,
                5
            )
            .is_empty()
        );
    }

    #[test]
    fn everyday_contexts_return_natural_words_without_fragments_or_echo() {
        let normal = InputContext::default();
        let mut bigram = BigramTable::default();
        bigram.next_map.insert(
            "家".to_owned(),
            vec![("乡村".to_owned(), 2.0), ("庄园".to_owned(), 1.8)],
        );
        let personal = PersonalLearner::new();

        for ctx in [
            "我", "你", "喜欢", "吃饭", "大家", "不好", "手机", "工作", "北京", "你好", "谢谢",
            "现在",
        ] {
            let preds = predict_next_words(
                &normal,
                ctx,
                &bigram,
                None,
                None,
                None,
                &personal,
                1000,
                5,
            );
            assert!(!preds.is_empty(), "expected predictions for {ctx}");
            assert!(!preds.contains(&ctx.to_owned()), "{ctx} echoed itself");
        }

        let dajia = predict_next_words(
            &normal,
            "大家",
            &bigram,
            None,
            None,
            None,
            &personal,
            1000,
            5,
        );
        assert!(!dajia.contains(&"乡村".to_owned()));
        assert!(!dajia.contains(&"庄园".to_owned()));

        assert!(!is_valid_prediction_candidate(
            "们的",
            "我",
            &bigram,
            None,
            true
        ));
        assert!(!is_valid_prediction_candidate(
            "庭的",
            "大家",
            &bigram,
            None,
            true
        ));
        assert!(!is_valid_prediction_candidate(
            "乡村",
            "大家",
            &bigram,
            None,
            false
        ));
    }

    #[test]
    fn personal_bigram_hotword_collocations_surface_and_respect_privacy() {
        let normal = InputContext::default();
        let private = InputContext::new(FieldKind::Normal, true);
        let base_bigram = BigramTable::default();
        let mut personal_bigram = BigramTable::default();
        personal_bigram
            .unigram_logp
            .insert("智能".to_owned(), 2.4);
        personal_bigram
            .unigram_logp
            .insert("DeepSeek".to_owned(), 2.8);
        personal_bigram
            .next_map
            .insert("具身".to_owned(), vec![("智能".to_owned(), 3.2)]);
        personal_bigram
            .next_map
            .insert("开源".to_owned(), vec![("DeepSeek".to_owned(), 3.0)]);
        let personal = PersonalLearner::new();

        let preds = predict_next_words(
            &normal,
            "具身",
            &base_bigram,
            Some(&personal_bigram),
            None,
            None,
            &personal,
            1000,
            5,
        );
        assert_eq!(preds.first().map(String::as_str), Some("智能"));

        let mixed = predict_next_words(
            &normal,
            "开源",
            &base_bigram,
            Some(&personal_bigram),
            None,
            None,
            &personal,
            1000,
            5,
        );
        assert_eq!(mixed.first().map(String::as_str), Some("DeepSeek"));

        assert!(predict_next_words(
            &private,
            "具身",
            &base_bigram,
            Some(&personal_bigram),
            None,
            None,
            &personal,
            1000,
            5,
        )
        .is_empty());
    }
}
