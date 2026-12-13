//! 风险提示：内置软件/目录名单 + 通用风险条款。
//! 用户选择源目录后，按目录名关键字匹配名单，给出风险等级与原因。

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RiskLevel {
    Safe,     // 社区普遍验证可用
    Caution,  // 通常可用，但有注意事项
    Danger,   // 强烈不建议，绝大多数情况会出问题
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            RiskLevel::Safe => "较安全",
            RiskLevel::Caution => "需注意",
            RiskLevel::Danger => "高风险",
        }
    }
}

pub struct RiskEntry {
    /// 匹配的目录/软件名关键字（小写）
    pub key: &'static str,
    pub level: RiskLevel,
    pub why: &'static str,
}

/// 常见软件与目录的 Junction 兼容性名单。
/// 说明基于社区普遍经验，仅作提示，不保证绝对正确。
pub static RISK_LIST: &[RiskEntry] = &[
    // ── 高风险：系统核心、有路径校验/自保护/驱动级组件 ──
    RiskEntry { key: "windows", level: RiskLevel::Danger, why: "Windows 系统目录。移动会导致系统无法启动或更新失败，绝对不要操作。" },
    RiskEntry { key: "program files", level: RiskLevel::Danger, why: "系统程序目录。大量软件在此写入注册表绝对路径，移动后可能批量失效。" },
    RiskEntry { key: "system32", level: RiskLevel::Danger, why: "系统核心目录，禁止移动。" },
    RiskEntry { key: "appdata\\local\\packages", level: RiskLevel::Danger, why: "UWP/商店应用沙盒目录，依赖精确路径与权限，Junction 会破坏其清单校验。" },
    RiskEntry { key: "360", level: RiskLevel::Danger, why: "安全软件多带自保护与驱动，路径变化会触发防护或导致异常。" },
    RiskEntry { key: "tencent", level: RiskLevel::Danger, why: "部分组件含驱动与自检逻辑，建议只用软件自带的迁移功能。" },
    RiskEntry { key: "kaspersky", level: RiskLevel::Danger, why: "杀毒软件有自保护驱动，不支持目录迁移。" },
    RiskEntry { key: "firewall", level: RiskLevel::Danger, why: "安全/防火墙类软件通常有驱动与路径绑定。" },
    RiskEntry { key: " antivirus", level: RiskLevel::Danger, why: "杀毒类软件普遍带自保护，不建议移动。" },
    RiskEntry { key: "database", level: RiskLevel::Danger, why: "数据库目录对路径与锁文件敏感，运行中断裂风险高。" },
    RiskEntry { key: "mysql", level: RiskLevel::Danger, why: "数据库数据目录，路径变更需专门配置，不建议用 Junction。" },
    RiskEntry { key: "postgres", level: RiskLevel::Danger, why: "数据库数据目录，路径变更需专门配置，不建议用 Junction。" },
    RiskEntry { key: "mssql", level: RiskLevel::Danger, why: "数据库数据目录，路径变更需专门配置，不建议用 Junction。" },

    // ── 需注意：通常可用，但升级/校验/多开可能有问题 ──
    RiskEntry { key: "steam", level: RiskLevel::Caution, why: "游戏库可用 Junction 迁移，但建议优先用 Steam 自带的库文件夹功能；升级时先确认游戏未运行。" },
    RiskEntry { key: "epic", level: RiskLevel::Caution, why: "游戏平台建议用自带迁移功能，直接搬目录可能导致校验失败需重新下载。" },
    RiskEntry { key: "battle.net", level: RiskLevel::Caution, why: "战网客户端会校验安装路径，迁移后可能需要修复。" },
    RiskEntry { key: "wechat files", level: RiskLevel::Caution, why: "微信文件目录一般可用，但请先完全退出微信，否则可能占用文件。" },
    RiskEntry { key: "weixin", level: RiskLevel::Caution, why: "微信相关目录，迁移前务必完全退出程序。" },
    RiskEntry { key: "qq", level: RiskLevel::Caution, why: "QQ 目录一般可用，迁移前请完全退出，注意聊天记录完整性。" },
    RiskEntry { key: "npm", level: RiskLevel::Caution, why: "缓存类目录通常安全，但请确保相关命令行工具未在运行。" },
    RiskEntry { key: "cache", level: RiskLevel::Caution, why: "缓存目录通常适合迁移，删除缓存一般不影响程序；确认程序未占用。" },
    RiskEntry { key: "node_modules", level: RiskLevel::Caution, why: "依赖目录迁移后一般可用，但 Windows 下路径过长可能触发问题。" },
    RiskEntry { key: "docker", level: RiskLevel::Caution, why: "Docker 数据目录请用其设置界面迁移，直接搬可能导致镜像丢失。" },
    RiskEntry { key: "wsl", level: RiskLevel::Caution, why: "WSL 发行版请用 wsl --export/import 迁移，不要直接搬目录。" },

    // ── 较安全：常见的用户数据/缓存目录 ──
    RiskEntry { key: "desktop", level: RiskLevel::Caution, why: "桌面目录迁移会影响部分程序默认保存位置，且依赖当前用户配置。" },
    RiskEntry { key: "documents", level: RiskLevel::Caution, why: "文档目录是很多程序的默认位置，迁移前确认无程序正在写入。" },
    RiskEntry { key: "downloads", level: RiskLevel::Safe, why: "下载目录是纯用户数据，通常适合迁移。" },
    RiskEntry { key: "pictures", level: RiskLevel::Safe, why: "图片目录是纯用户数据，通常适合迁移。" },
    RiskEntry { key: "videos", level: RiskLevel::Safe, why: "视频目录是纯用户数据，通常适合迁移。" },
    RiskEntry { key: "music", level: RiskLevel::Safe, why: "音乐目录是纯用户数据，通常适合迁移。" },
    RiskEntry { key: "games", level: RiskLevel::Caution, why: "游戏目录迁移前请确认游戏平台支持，且游戏未运行。" },
];

/// 通用风险条款（无论名单是否命中，创建前都必须展示并勾选）。
pub static GENERAL_WARNINGS: &[&str] = &[
    "迁移前请完整关闭相关软件，否则文件被占用会导致复制不完整。",
    "强烈建议先备份重要数据，迁移过程一旦中断可能需要手动恢复。",
    "并非所有软件都支持 Junction：带驱动、自保护、路径校验的程序迁移后可能异常或无法启动。",
    "不要对 Windows、Program Files、系统组件、数据库、安全软件使用本工具。",
    "Junction 仅对本地 NTFS 卷有效，目标路径必须位于本机 NTFS 磁盘。",
    "删除链接时本工具只移除链接本身，不会删除目标目录里的数据。",
];

/// 匹配结果
#[derive(Clone)]
pub struct RiskReport {
    pub level: RiskLevel,
    pub reasons: Vec<String>,
}

/// 分析一个源目录的风险。
pub fn analyze(path: &Path) -> RiskReport {
    let full = path.to_string_lossy().to_lowercase().replace('/', "\\");
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    let mut level = RiskLevel::Safe;
    let mut reasons = Vec::new();

    for entry in RISK_LIST {
        // 同时匹配完整路径和末级目录名，取命中条目里最高的风险等级。
        let hit = full.contains(entry.key) || name.contains(entry.key);
        if hit {
            if rank(entry.level) > rank(level) {
                level = entry.level;
            }
            reasons.push(format!("[{}] {}", entry.level.label(), entry.why));
        }
    }

    // 没有任何名单命中时，给一句中性说明，避免用户误以为"检查通过=绝对安全"。
    if reasons.is_empty() {
        reasons.push("名单中未找到该目录，无法判断兼容性。请自行确认软件是否依赖固定路径。".into());
    }

    RiskReport { level, reasons }
}

fn rank(l: RiskLevel) -> u8 {
    match l {
        RiskLevel::Safe => 1,
        RiskLevel::Caution => 2,
        RiskLevel::Danger => 3,
    }
}
