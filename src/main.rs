#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod junction;
mod migrate;
mod processes;
mod risk;
mod validate;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use eframe::egui;
use migrate::{MigrateTask, Phase, Progress};
use processes::OccupyingProcess;

// ─────────────────────────── 主题（仅浅色） ───────────────────────────

struct Theme {
    bg: egui::Color32,
    surface: egui::Color32,
    surface2: egui::Color32,
    border: egui::Color32,
    stripe: egui::Color32,
    hover: egui::Color32,
    text: egui::Color32,
    muted: egui::Color32,
    accent: egui::Color32,
    accent_soft: egui::Color32,
    warn: egui::Color32,
    bad: egui::Color32,
    ok: egui::Color32,
}

fn rgb(r: u8, g: u8, b: u8) -> egui::Color32 { egui::Color32::from_rgb(r, g, b) }

fn theme() -> Theme {
    Theme {
        bg: rgb(0xF2, 0xF5, 0xFA), surface: rgb(0xFF, 0xFF, 0xFF),
        surface2: rgb(0xE9, 0xEE, 0xF7), border: rgb(0xD5, 0xDD, 0xEA),
        stripe: rgb(0xF6, 0xF8, 0xFC), hover: rgb(0xE4, 0xEE, 0xFB),
        text: rgb(0x1E, 0x25, 0x33), muted: rgb(0x6B, 0x76, 0x8A),
        accent: rgb(0x00, 0x67, 0xC0), accent_soft: rgb(0xC7, 0xE0, 0xFB),
        warn: rgb(0x9A, 0x63, 0x00), bad: rgb(0xC4, 0x2B, 0x2B), ok: rgb(0x0E, 0x7A, 0x3D),
    }
}

fn configure_styles(ctx: &egui::Context) {
    let t = theme();
    let mut v = egui::Visuals::light();
    v.panel_fill = t.bg;
    v.window_fill = t.surface;
    v.window_stroke = egui::Stroke::new(1.0_f32,t.border);
    v.faint_bg_color = t.stripe;
    v.extreme_bg_color = t.bg;
    v.code_bg_color = t.surface2;

    fn skin(w: &mut egui::style::WidgetVisuals, bg: egui::Color32, border: egui::Stroke, fg: egui::Stroke) {
        w.weak_bg_fill = bg; w.bg_fill = bg; w.bg_stroke = border; w.fg_stroke = fg;
    }
    let border = egui::Stroke::new(1.0_f32,t.border);
    let fg = egui::Stroke::new(1.0_f32,t.text);
    let fg_on_accent = egui::Stroke::new(1.0_f32,rgb(0xFF, 0xFF, 0xFF));
    skin(&mut v.widgets.noninteractive, t.surface, border, fg);
    skin(&mut v.widgets.inactive, t.surface2, border, fg);
    skin(&mut v.widgets.hovered, t.hover, border, fg);
    skin(&mut v.widgets.active, t.accent, egui::Stroke::NONE, fg_on_accent);
    skin(&mut v.widgets.open, t.accent_soft, border, fg);
    v.selection.bg_fill = t.accent_soft;
    v.selection.stroke = egui::Stroke::new(1.0_f32,t.accent);
    v.hyperlink_color = t.accent;
    // Dark 也铺同一套浅色，避免系统主题切换时露出默认深色
    ctx.set_visuals_of(egui::Theme::Dark, v.clone());
    ctx.set_visuals_of(egui::Theme::Light, v);
    ctx.set_theme(egui::Theme::Light);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 4.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::new(13.0, egui::FontFamily::Proportional));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::new(13.0, egui::FontFamily::Proportional));
        s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::new(18.0, egui::FontFamily::Proportional));
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::new(11.5, egui::FontFamily::Proportional));
    });
}

fn configure_fonts(cc: &eframe::CreationContext<'_>) {
    let mut fonts = egui::FontDefinitions::default();
    let cjk_paths = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyhl.ttc",
        "C:\\Windows\\Fonts\\simhei.ttf",
    ];
    for path in cjk_paths {
        if !std::path::Path::new(path).exists() { continue }
        if let Ok(data) = std::fs::read(path) {
            if data.is_empty() { continue }
            let font: egui::FontData = egui::FontData::from_owned(data);
            fonts.font_data.insert("cjk".to_string(), font.into());
            // 中文界面：比例字体把中文字体放最前，ASCII 也用雅黑，观感统一
            let prop = fonts.families.entry(egui::FontFamily::Proportional).or_default();
            if !prop.iter().any(|f| f == "cjk") { prop.insert(0, "cjk".to_string()); }
            // 等宽字体：保留原等宽字体在前，中文作为 fallback。
            // 之前只配了 Proportional，导致 monospace 路径里的中文全部变成方框。
            let mono = fonts.families.entry(egui::FontFamily::Monospace).or_default();
            if !mono.iter().any(|f| f == "cjk") { mono.push("cjk".to_string()); }
            break;
        }
    }
    cc.egui_ctx.set_fonts(fonts);
}

/// 统一的卡片容器：白底、圆角、细边框、轻投影，用来撑出层次。
/// `width` 是所有卡片共用的固定宽度（由 CentralPanel 统一算一次），
/// 这样滚动区内外的卡片宽度完全一致、左右边距对称——不能用各自的 available_width，
/// 因为滚动条会让区内/区外算出不同的值。
fn card(ui: &mut egui::Ui, t: &Theme, width: f32, fill: egui::Color32, inner: impl FnOnce(&mut egui::Ui)) {
    // Frame 最终宽度 = 内容 min_rect 宽度 + inner_margin(13*2) + stroke(1*2) = 内容宽 + 28。
    // 内容渲染完后补一个「(width-28) 宽、零高度」占位把 min_rect 撑到 width-28，
    // 这样 Frame 总宽 = width，正好落在 CentralPanel 留出的对称边距里。
    // 不能用 set_width(width)：那设的是 Frame 内容区宽度，Frame 再加 28 会超宽、右侧贴边。
    let fill_w = (width - 28.0).max(0.0);
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, t.border))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(13, 11))
        .shadow(egui::epaint::Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: egui::Color32::from_black_alpha(16),
        })
        .show(ui, |ui| {
            inner(ui);
            let _ = ui.allocate_exact_size(egui::vec2(fill_w, 0.0), egui::Sense::hover());
        });
}

/// 圆形序号徽章 + 标题 + 说明，放在卡片顶部。
fn step_header(ui: &mut egui::Ui, t: &Theme, num: &str, title: &str, desc: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(21.0, 21.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 10.5, t.accent);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            num,
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
            egui::Color32::WHITE,
        );
        ui.label(egui::RichText::new(title).strong().size(13.5).color(t.text));
        ui.label(egui::RichText::new(desc).size(11.5).color(t.muted));
    });
}

// ─────────────────────────── 状态 ───────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Tab { Create, Manage }

#[derive(Clone)]
struct LinkItem {
    link: PathBuf,
    target: String,
    target_exists: bool,
}

#[derive(Clone)]
enum Dialog {
    /// 风险确认：列出风险条款 + 强制勾选
    ConfirmMigrate { source: PathBuf, target: PathBuf, risk: risk::RiskReport, acknowledged: bool, force_close: bool, occupants: Vec<OccupyingProcess>, warning: Option<String> },
    /// 发现锁定文件或占用进程：提示先手动关闭，强制关闭为非默认选项
    Occupied { source: PathBuf, target: PathBuf, risk: risk::RiskReport, occupants: Vec<OccupyingProcess>, locked_files: Vec<PathBuf>, warning: Option<String>, force_close: bool },
    ConfirmRemove { link: PathBuf, target: String },
    Result { ok: bool, message: String },
    About,
}

struct App {
    tab: Tab,
    source: String,
    target: String,
    source_error: Option<String>,
    target_error: Option<String>,
    risk_report: Option<risk::RiskReport>,
    scan_root: String,
    links: Vec<LinkItem>,
    scan_rx: Option<Receiver<Vec<LinkItem>>>,
    scanning: bool,
    rx: Option<Receiver<Progress>>,
    progress: Option<Progress>,
    running: bool,
    dialog: Option<Dialog>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            tab: Tab::Create, source: String::new(), target: String::new(),
            source_error: None, target_error: None, risk_report: None,
            scan_root: String::new(), links: Vec::new(), scan_rx: None, scanning: false,
            rx: None, progress: None, running: false, dialog: None,
        }
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_styles(&cc.egui_ctx);
        configure_fonts(cc);
        let mut app = App::default();
        // 演示/试用：预填示例路径，方便直接查看启用态（不影响正常使用）
        if std::env::args().any(|a| a == "--demo-invalid") {
            // 演示非法路径：磁盘根目录 + 系统目录，验证规格校验红字提示
            app.source = r"C:\".into();
            app.target = r"C:\Windows\Temp\NewApp".into();
        } else if std::env::args().any(|a| a == "--demo-paths") {
            if std::env::args().any(|a| a == "--demo-manage") {
                // 管理页演示：扫描用户目录，显示真实的 Junction 列表（验证中文字体）
                app.tab = Tab::Manage;
                app.scan_root = r"C:\Users\Administrator".into();
                app.start_scan();
            } else {
                app.source = r"C:\Users\Administrator\AppData\Local\SomeApp".into();
                app.target = r"C:\DirLinkDemo\SomeApp".into();
            }
        }
        app
    }

    fn tick(&mut self) {
        // 路径规格实时校验（结果缓存，供输入框下方提示与按钮启用判断）
        self.source_error = if self.source.trim().is_empty() {
            None
        } else {
            validate::validate_source(Path::new(self.source.trim())).err()
        };
        self.target_error = if self.target.trim().is_empty() {
            None
        } else {
            validate::validate_target(Path::new(self.target.trim())).err()
        };

        // 接收后台扫描结果
        if let Some(rx) = &self.scan_rx {
            if let Ok(items) = rx.try_recv() {
                self.links = items;
                self.scanning = false;
                self.scan_rx = None;
            }
        }

        let mut done_action = false;
        if let Some(rx) = &self.rx {
            while let Ok(p) = rx.try_recv() {
                match &p.phase {
                    Phase::Done => {
                        done_action = true;
                        self.dialog = Some(Dialog::Result { ok: true, message: "迁移完成，目录联接已创建。原位置现在指向新位置，软件无感知。".into() });
                    }
                    Phase::Failed(e) => {
                        self.dialog = Some(Dialog::Result { ok: false, message: e.clone() });
                    }
                    _ => {}
                }
                if matches!(p.phase, Phase::Done | Phase::Failed(_)) {
                    self.running = false;
                }
                self.progress = Some(p);
            }
        }
        if done_action { self.rescan(); }
    }

    /// 在后台线程递归扫描，避免目录多时卡住界面。
    fn start_scan(&mut self) {
        if self.scan_root.trim().is_empty() { return }
        let root = PathBuf::from(self.scan_root.trim());
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        self.scanning = true;
        self.links.clear();
        thread::spawn(move || {
            // 深度与数量都设上限，避免扫整块盘卡死。
            // 遇到 reparse point 只记录、不跟随（否则会沿 Junction 跳到目标目录甚至成环）。
            const MAX_DEPTH: usize = 8;
            const MAX_ITEMS: usize = 200;
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let mut items: Vec<LinkItem> = Vec::new();
            let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];

            while let Some((dir, depth)) = stack.pop() {
                if items.len() >= MAX_ITEMS || std::time::Instant::now() >= deadline { break }
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let p = e.path();
                    if junction::is_reparse_point(&p) {
                        match junction::read_target(&p) {
                            Ok(t) => items.push(LinkItem { link: p, target: t.display().to_string(), target_exists: junction::exists(&t) }),
                            Err(_) => items.push(LinkItem { link: p, target: "（非 Junction 的重解析点，已忽略删除）".into(), target_exists: false }),
                        }
                        continue;
                    }
                    if depth < MAX_DEPTH && e.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                        stack.push((p, depth + 1));
                    }
                }
            }
            // 绿色（目标存在、链接有效）永远排在红色（目标丢失或非 Junction）之上；
            // 同色内仍按路径排序，保证列表稳定。
            items.sort_by(|a, b| {
                b.target_exists
                    .cmp(&a.target_exists)
                    .then_with(|| a.link.cmp(&b.link))
            });
            let _ = tx.send(items);
        });
    }

    /// 迁移完成后刷新：若当前在管理页则重新扫描
    fn rescan(&mut self) {
        if !self.scan_root.trim().is_empty() { self.start_scan(); }
    }

    /// 发起迁移：先检测锁定文件与占用进程。
    fn request_migrate(&mut self) {
        let source = PathBuf::from(self.source.trim());
        let target = PathBuf::from(self.target.trim());
        if let Err(e) = migrate::precheck(&MigrateTask { source: source.clone(), target: target.clone() }) {
            self.dialog = Some(Dialog::Result { ok: false, message: e });
            return;
        }
        let risk = risk::analyze(&source);
        self.show_occupancy_dialog(source, target, risk, false);
    }

    /// 按占用检测结果决定弹确认窗还是占用提示窗；检测受限时保留提示不吞错。
    fn show_occupancy_dialog(&mut self, source: PathBuf, target: PathBuf, risk: risk::RiskReport, force_close: bool) {
        let occ = processes::inspect(&source);
        if occ.locked_files.is_empty() {
            self.dialog = Some(Dialog::ConfirmMigrate {
                source, target, risk, acknowledged: false, force_close,
                occupants: Vec::new(), warning: occ.error,
            });
        } else {
            self.dialog = Some(Dialog::Occupied {
                source, target, risk, occupants: occ.processes,
                locked_files: occ.locked_files, warning: occ.error, force_close,
            });
        }
    }

    fn launch_migrate(&mut self, source: PathBuf, target: PathBuf, kill: &[OccupyingProcess]) {
        if !kill.is_empty() {
            let mut failed = Vec::new();
            for p in kill {
                if !processes::terminate(p.pid) { failed.push(p.name.clone()); }
            }
            if !failed.is_empty() {
                self.dialog = Some(Dialog::Result { ok: false, message: format!("以下进程无法强制结束：{}。请先手动关闭后重试。", failed.join("、")) });
                return;
            }
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.progress = None;
        self.running = true;
        migrate::start(MigrateTask { source, target }, tx);
    }
}

fn main() -> eframe::Result<()> {
    // 窗口标题栏 / 任务栏图标：用项目自己的链条图标，替换 eframe 默认的 "e"
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../resources/dirlink-icon.png"))
        .expect("内置图标 PNG 损坏");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([920.0, 620.0])
            .with_min_inner_size([760.0, 460.0])
            .with_title("DirLink · 目录联接管理")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native("DirLink", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

// ─────────────────────────── UI 渲染 ───────────────────────────

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(300));
        self.tick();
        let t = theme();

        // 显式给内容区设置左右对称内边距（各 16px）。
        // 之前用 CentralPanel 默认 frame，egui 默认左右 margin 几乎为 0 且不对称，
        // 卡片宽度=available_width 时右边框几乎贴住窗口右缘。这里锁死左右边距，
        // 所有卡片共用这一坐标系，左右自然对称、都不贴边。
        let panel_frame = egui::Frame::new()
            .fill(t.bg)
            .inner_margin(egui::Margin::symmetric(16, 10));
        egui::CentralPanel::default().frame(panel_frame).show(ctx, |ui| {
            // 顶栏：紧凑
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("DirLink").strong().size(16.0).color(t.text));
                ui.label(egui::RichText::new("目录联接 · 安全迁移").color(t.muted).size(12.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("帮助").clicked() { self.dialog = Some(Dialog::About) }
                });
            });
            ui.separator();

            // 两个 Tab：自定义按钮，选中态蓝底白字。
            // 不再用 SelectableLabel——它会画一条难看的左侧选中竖条。
            ui.horizontal(|ui| {
                let gap = ui.spacing().item_spacing.x;
                let w = (ui.available_width() - gap) / 2.0;
                let tab_btn = |label: &str, active: bool| {
                    let fill = if active { t.accent } else { t.surface };
                    let fg = if active { rgb(0xFF, 0xFF, 0xFF) } else { t.text };
                    let stroke = if active { t.accent } else { t.border };
                    egui::Button::new(egui::RichText::new(label).strong().size(13.0).color(fg))
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0_f32, stroke))
                        .corner_radius(6.0)
                };
                if ui.add_sized([w, 32.0], tab_btn("创建 / 迁移", self.tab == Tab::Create)).clicked() {
                    self.tab = Tab::Create;
                }
                if ui.add_sized([w, 32.0], tab_btn("管理链接", self.tab == Tab::Manage)).clicked() {
                    self.tab = Tab::Manage;
                }
            });
            ui.add_space(9.0);

            let tab = self.tab;
            // 统一纵向滚动：内容超出窗口高度（小尺寸窗口）时出现滚动条，
            // 「开始迁移」与进度区位于风险说明之前，首屏即可操作。
            egui::ScrollArea::vertical()
                .id_salt("main_content_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let content_w = ui.available_width();
                    match tab {
                        Tab::Create => self.render_create(ui, &t, content_w),
                        Tab::Manage => self.render_manage(ui, &t, content_w),
                    }
                    ui.add_space(8.0);
                });
        });

        self.render_dialogs(ctx, &t);
    }
}

impl App {
    fn render_create(&mut self, ui: &mut egui::Ui, t: &Theme, content_w: f32) {
        // 顶部说明条：淡蓝底卡片，和下面的步骤卡片形成层次
        card(ui, t, content_w, t.accent_soft, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("●").color(t.accent).size(9.0));
                ui.label(
                    egui::RichText::new("把软件目录搬到其它磁盘，原位自动变成链接，软件无感知。")
                        .color(t.text).size(12.0),
                );
            });
        });
        ui.add_space(9.0);

        // ── 步骤 1：源目录 ──
        card(ui, t, content_w, t.surface, |ui| {
            step_header(ui, t, "1", "源目录", "要搬走的软件文件夹");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let browse_w = 66.0;
                // 基于统一宽度派生，额外留 16px 吸收输入框内部 padding 与按钮最小宽度造成的溢出，
                // 避免把卡片右侧撑破导致右边距变小。
                let w = (content_w - 28.0 - 16.0 - browse_w - ui.spacing().item_spacing.x).max(100.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.source)
                        .desired_width(w)
                        .hint_text("例如 C:\\Users\\me\\AppData\\Local\\SomeApp"),
                );
                if ui.add_sized([browse_w, 22.0], egui::Button::new("浏览…")).clicked() {
                    if let Some(p) = pick_folder() { self.source = p; self.risk_report = None; }
                }
            });
            ui.label(egui::RichText::new("规格：本机 NTFS 固定磁盘上的具体子文件夹；不能是磁盘根目录或系统目录。").color(t.muted).size(11.0));
            if let Some(e) = &self.source_error {
                ui.label(egui::RichText::new(format!("✕ {e}")).color(t.bad).size(11.5).strong());
            }
        });
        ui.add_space(9.0);

        // ── 步骤 2：目标位置 ──
        card(ui, t, content_w, t.surface, |ui| {
            step_header(ui, t, "2", "目标位置", "数据要搬到的空文件夹");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let browse_w = 66.0;
                let w = (content_w - 28.0 - 16.0 - browse_w - ui.spacing().item_spacing.x).max(100.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.target)
                        .desired_width(w)
                        .hint_text("例如 D:\\Moved\\SomeApp"),
                );
                if ui.add_sized([browse_w, 22.0], egui::Button::new("浏览…")).clicked() {
                    if let Some(p) = pick_folder() { self.target = p; }
                }
            });
            ui.label(egui::RichText::new("规格：本机 NTFS 固定磁盘上尚不存在的空位置；不能是磁盘根目录或系统目录。").color(t.muted).size(11.0));
            if let Some(e) = &self.target_error {
                ui.label(egui::RichText::new(format!("✕ {e}")).color(t.bad).size(11.5).strong());
            }
        });

        // ── 进度区（位于操作按钮上方，迁移中第一时间可见）──
        if let Some(p) = &self.progress {
            ui.add_space(9.0);
            card(ui, t, content_w, t.surface, |ui| {
                ui.label(egui::RichText::new(p.phase.label()).strong().color(t.accent));
                let frac = if p.bytes_total > 0 { p.bytes_done as f32 / p.bytes_total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).show_percentage().text(format!(
                    "{}/{} 个文件 · {}/{}",
                    p.files_done, p.files_total, fmt_size(p.bytes_done), fmt_size(p.bytes_total)
                )));
                ui.label(egui::RichText::new(format!("当前：{}", p.current_file)).color(t.muted));
                if !matches!(p.phase, Phase::Done | Phase::Failed(_)) {
                    let eta = p.eta_secs.map(|s| format!("剩余约 {} 秒", s)).unwrap_or_else(|| "计算中…".into());
                    ui.label(egui::RichText::new(format!("速度 {}/s · {}", fmt_size(p.speed as u64), eta)).color(t.muted));
                }
            });
        }

        // ── 底部操作栏：主按钮居中，提示紧跟其下（风险说明移至最下方，不再挤占首屏）──
        ui.add_space(9.0);
        card(ui, t, content_w, t.surface, |ui| {
            ui.vertical_centered(|ui| {
                let filled = !self.source.trim().is_empty() && !self.target.trim().is_empty();
                let valid = self.source_error.is_none() && self.target_error.is_none();
                let enabled = filled && valid && !self.running;
                let size = [168.0, 36.0];
                let btn = if enabled {
                    // 可点：主题强调色实心按钮、白字加粗
                    ui.add_sized(size, egui::Button::new(
                        egui::RichText::new("开始迁移").color(egui::Color32::WHITE).strong().size(14.0))
                        .fill(t.accent)
                        .stroke(egui::Stroke::new(1.0_f32, t.accent))
                        .corner_radius(7.0))
                } else {
                    // 不可点：灰色底 + 灰字 + 边框，仍是一个按钮的样子
                    ui.add_sized(size, egui::Button::new(
                        egui::RichText::new("开始迁移").color(t.muted).size(14.0))
                        .fill(t.surface2)
                        .stroke(egui::Stroke::new(1.0_f32, t.border))
                        .corner_radius(7.0)
                        .sense(egui::Sense::hover()))
                };
                if enabled && btn.clicked() {
                    self.request_migrate();
                }
                ui.add_space(5.0);
                // 说明当前按钮为何不可点；启用后给出就绪提示，保持布局稳定
                if self.running {
                    ui.label(egui::RichText::new("迁移进行中，请勿关闭程序…").color(t.warn).size(11.5));
                } else if !filled {
                    ui.label(egui::RichText::new("请先填写源目录和目标位置").color(t.muted).size(11.5));
                } else if !valid {
                    ui.label(egui::RichText::new("路径不符合规格，请按上方红字提示修改").color(t.bad).size(11.5));
                } else {
                    ui.label(egui::RichText::new("已就绪 · 点击开始迁移").color(t.ok).size(11.5));
                }
            });
        });

        // ── 风险提示（放在操作栏最下方，窗口较矮时通过滚动查看）──
        let source_path = PathBuf::from(self.source.trim());
        if !self.source.trim().is_empty() {
            ui.add_space(9.0);
            let report = risk::analyze(&source_path);
            let (color, label) = match report.level {
                risk::RiskLevel::Danger => (t.bad, "高风险 · 强烈不建议"),
                risk::RiskLevel::Caution => (t.warn, "需注意 · 请先确认"),
                risk::RiskLevel::Safe => (t.ok, "较安全"),
            };
            card(ui, t, content_w, t.surface, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("●").color(color).size(10.0));
                    ui.label(egui::RichText::new("风险提示").strong().size(13.0).color(t.text));
                    ui.label(egui::RichText::new(label).strong().size(12.0).color(color));
                });
                ui.add_space(4.0);
                for reason in &report.reasons {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("•").color(color));
                        ui.label(egui::RichText::new(reason).color(t.text));
                    });
                }
                ui.add_space(5.0);
                ui.separator();
                ui.add_space(3.0);
                ui.label(egui::RichText::new("通用风险条款（请务必阅读）").strong().size(11.5).color(t.muted));
                for w in risk::GENERAL_WARNINGS {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("•").color(t.muted));
                        ui.label(egui::RichText::new(*w).color(t.muted));
                    });
                }
            });
        }

        // ── 常驻风险须知：位于页面最底部 ──
        ui.add_space(9.0);
        card(ui, t, content_w, t.surface, |ui| {
            ui.label(egui::RichText::new("⚠ 使用前必读").strong().size(13.0).color(t.warn));
            ui.add_space(5.0);
            for w in [
                "只迁移普通软件目录，不要选系统盘根目录或 Windows / Program Files 等系统目录。",
                "目标必须是本机 NTFS 固定磁盘上的空位置，网络盘、U 盘不支持。",
                "迁移前请关闭正在使用该目录的软件，否则复制可能不完整。",
                "删除链接时只删链接本身，目标数据会完整保留。",
            ] {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("•").color(t.muted));
                    ui.label(egui::RichText::new(w).color(t.muted).size(11.5));
                });
            }
        });
    }

    fn render_manage(&mut self, ui: &mut egui::Ui, t: &Theme, content_w: f32) {
        // 顶部说明条
        card(ui, t, content_w, t.accent_soft, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("●").color(t.accent).size(9.0));
                ui.label(
                    egui::RichText::new("递归扫描父目录及其子目录，列出其中的目录联接。删除链接不会删除目标数据。")
                        .color(t.text).size(12.0),
                );
            });
        });
        ui.add_space(9.0);

        // 沿用外层统一滚动区与同一内容宽度坐标系，保证左右边距对称。
        {
            // ── 扫描输入卡片 ──
            card(ui, t, content_w, t.surface, |ui| {
                step_header(ui, t, "1", "扫描父目录", "列出其中的所有目录联接");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let browse_w = 66.0;
                    let scan_w = 52.0;
                    let spacing = ui.spacing().item_spacing.x;
                    // 先扣掉两个按钮和间距，输入框取剩余；用剩余空间而非硬下限，避免挤出按钮
                    let remain = content_w - 28.0 - 16.0 - browse_w - scan_w - spacing * 2.0;
                    let w = remain.max(100.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.scan_root)
                            .desired_width(w)
                            .hint_text("例如 D:\\Moved"),
                    );
                    if ui.add_sized([browse_w, 22.0], egui::Button::new("浏览…")).clicked() {
                        if let Some(p) = pick_folder() { self.scan_root = p; }
                    }
                    if ui.add_sized([scan_w, 22.0], egui::Button::new(if self.scanning { "扫描中" } else { "扫描" })).clicked() {
                        self.start_scan();
                    }
                });
            });
            ui.add_space(9.0);

            // ── 结果列表 ──
            if self.scanning {
                card(ui, t, content_w, t.surface, |ui| {
                    ui.label(egui::RichText::new("正在递归扫描子目录…").color(t.accent).size(12.0));
                });
            } else if self.links.is_empty() {
                card(ui, t, content_w, t.surface, |ui| {
                    ui.label(egui::RichText::new("暂无链接。输入父目录并点击「扫描」。").color(t.muted).size(12.0));
                });
            } else {
                for item in &self.links {
                    let c = if item.target_exists { t.ok } else { t.bad };
                    card(ui, t, content_w, t.surface, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("链接").color(t.muted).size(11.5));
                            ui.label(egui::RichText::new(item.link.display().to_string()).monospace().size(12.5));
                        });
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("指向").color(t.muted).size(11.5));
                            ui.label(egui::RichText::new(&item.target).monospace().color(c).size(12.0));
                            if !item.target_exists {
                                ui.label(egui::RichText::new("目标已不存在").color(t.bad).size(11.5));
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("删除链接").clicked() {
                                self.dialog = Some(Dialog::ConfirmRemove {
                                    link: item.link.clone(), target: item.target.clone(),
                                });
                            }
                            ui.label(egui::RichText::new("只删链接，目标数据保留").color(t.muted).size(11.0));
                        });
                    });
                    ui.add_space(7.0);
                }
            }
            ui.add_space(2.0);
        }
    }
}

impl App {
    fn render_dialogs(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some(dialog) = self.dialog.clone() else { return };
        let mut close = false;
        let mut launch: Option<(PathBuf, PathBuf, Vec<OccupyingProcess>)> = None;

        let title = match &dialog {
            Dialog::ConfirmMigrate { .. } => "确认迁移",
            Dialog::Occupied { .. } => "检测到程序正在使用",
            Dialog::ConfirmRemove { .. } => "确认删除链接",
            Dialog::Result { .. } => "操作结果",
            Dialog::About => "关于 DirLink",
        };
        // 传 open 参数，标题栏才会出现 X 关闭按钮
        let mut is_open = true;
        egui::Window::new(title)
            .open(&mut is_open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(620.0);
                ui.add_space(4.0);
                match &dialog {
                    Dialog::ConfirmMigrate { source, target, risk, acknowledged, force_close, occupants, warning } => {
                        ui.label(egui::RichText::new("请确认以下信息：").strong().color(t.text));
                        ui.label(egui::RichText::new(format!("源目录：{}", source.display())).color(t.text));
                        ui.label(egui::RichText::new(format!("目标位置：{}", target.display())).color(t.text));
                        ui.add_space(6.0);
                        let level_color = match risk.level {
                            risk::RiskLevel::Danger => t.bad,
                            risk::RiskLevel::Caution => t.warn,
                            risk::RiskLevel::Safe => t.ok,
                        };
                        ui.label(egui::RichText::new(format!("风险等级：{}", risk.level.label())).strong().color(level_color));
                        if let Some(w) = warning {
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(w.as_str()).color(t.warn));
                        }
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("我已阅读并理解上述风险，确认继续").color(t.text));
                        // 勾选框状态用可变副本，见下方处理
                        let mut ack = *acknowledged;
                        ui.checkbox(&mut ack, "确认继续迁移");
                        let mut fc = *force_close;
                        if !occupants.is_empty() {
                            ui.checkbox(&mut fc, "强制关闭占用进程（不推荐，可能导致数据丢失）");
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("取消").clicked() { close = true }
                            let ok = ui.add_enabled(ack, egui::Button::new("开始迁移")).clicked();
                            if ok {
                                let kill = if fc { occupants.clone() } else { Vec::new() };
                                launch = Some((source.clone(), target.clone(), kill));
                                close = true;
                            }
                        });
                        // 把勾选状态写回
                        if let Some(Dialog::ConfirmMigrate { acknowledged: a, force_close: f, .. }) = &mut self.dialog {
                            *a = ack; *f = fc;
                        }
                    }
                    Dialog::Occupied { source, target, risk, occupants, locked_files, warning, force_close } => {
                        ui.label(egui::RichText::new("源目录中有文件正被占用或无法删除：").strong().color(t.warn));
                        ui.add_space(4.0);
                        if !occupants.is_empty() {
                            ui.label(egui::RichText::new("占用进程：").strong().color(t.text));
                            for p in occupants {
                                ui.label(egui::RichText::new(format!("• {} (PID {})", p.name, p.pid)).color(t.text));
                            }
                        }
                        ui.label(egui::RichText::new("无法删除的文件：").strong().color(t.text));
                        for p in locked_files.iter().take(5) {
                            ui.label(egui::RichText::new(format!("• {}", p.display())).color(t.text));
                        }
                        if locked_files.len() > 5 {
                            ui.label(egui::RichText::new(format!("… 另有 {} 项", locked_files.len() - 5)).color(t.muted));
                        }
                        if let Some(w) = warning {
                            ui.label(egui::RichText::new(w.as_str()).color(t.warn));
                        }
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("请先手动关闭这些程序，然后点「我已关闭，继续」。").color(t.text));
                        ui.label(egui::RichText::new("强制关闭可能导致程序数据丢失，仅作为备用手段，默认不启用。").color(t.muted));
                        let mut fc = *force_close;
                        if !occupants.is_empty() {
                            ui.checkbox(&mut fc, "强制关闭以上进程后继续（不推荐）");
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("取消").clicked() { close = true }
                            if ui.button("我已关闭，继续").clicked() {
                                self.dialog = Some(Dialog::ConfirmMigrate {
                                    source: source.clone(), target: target.clone(), risk: risk.clone(),
                                    acknowledged: false, force_close: fc, occupants: occupants.clone(),
                                    warning: warning.clone(),
                                });
                            }
                            if ui.button("重新检测").clicked() {
                                self.show_occupancy_dialog(source.clone(), target.clone(), risk.clone(), fc);
                            }
                        });
                    }
                    Dialog::ConfirmRemove { link, target } => {
                        ui.label(egui::RichText::new("确定删除这个目录链接吗？").strong().color(t.text));
                        ui.label(egui::RichText::new(format!("链接：{}", link.display())).color(t.text));
                        ui.label(egui::RichText::new(format!("指向：{}", target)).color(t.muted));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("只会删除链接本身，目标目录里的数据不会被动。").color(t.ok));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("取消").clicked() { close = true }
                            if ui.button("删除链接").clicked() {
                                match junction::remove(link) {
                                    Ok(_) => self.dialog = Some(Dialog::Result { ok: true, message: "链接已删除，目标数据完整保留。".into() }),
                                    Err(e) => self.dialog = Some(Dialog::Result { ok: false, message: e }),
                                }
                                self.rescan();
                            }
                        });
                    }
                    Dialog::Result { ok, message } => {
                        ui.label(egui::RichText::new(message).color(if *ok { t.ok } else { t.bad }));
                        ui.add_space(8.0);
                        if ui.button("知道了").clicked() { close = true }
                    }
                    Dialog::About => {
                        ui.label(egui::RichText::new("DirLink · 目录联接管理").strong().size(16.0).color(t.accent));
                        ui.label(egui::RichText::new("版本 1.0.1").color(t.muted));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("用 Windows 原生目录联接（Junction）把软件目录搬到其它磁盘，原位自动变成链接，软件无感知。").color(t.text));
                        ui.label(egui::RichText::new("迁移前检测占用进程与软件风险，删除链接绝不触碰目标数据。").color(t.text));
                        ui.add_space(6.0);
                        ui.hyperlink_to("项目仓库", "https://github.com/wuya51/dirlink");
                        ui.add_space(12.0);
                        if ui.button("关闭").clicked() { close = true }
                    }
                }
            });
        if !is_open { close = true }
        if close { self.dialog = None }
        if let Some((s, t2, kill)) = launch { self.launch_migrate(s, t2, &kill) }
    }
}

fn fmt_size(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b < K { format!("{} B", bytes) }
    else if b < K * K { format!("{:.1} KB", b / K) }
    else if b < K * K * K { format!("{:.1} MB", b / (K * K)) }
    else { format!("{:.2} GB", b / (K * K * K)) }
}

/// 用 Windows 原生文件夹选择对话框。返回 None 表示用户取消。
#[cfg(target_os = "windows")]
fn pick_folder() -> Option<String> {
    use windows_sys::Win32::UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BROWSEINFOW, BIF_RETURNONLYFSDIRS};
    unsafe {
        let mut bi: BROWSEINFOW = std::mem::zeroed();
        bi.ulFlags = BIF_RETURNONLYFSDIRS;
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() { return None }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr());
        windows_sys::Win32::System::Com::CoTaskMemFree(pidl as *const _);
        if ok == 0 { return None }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}
