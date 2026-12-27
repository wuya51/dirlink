//! 目录迁移：把源目录的数据搬到目标位置，成功后在原位建立 Junction。
//!
//! 阶段：扫描 → 复制（同卷用 MoveFile 瞬时完成，跨卷并行复制）→ 校验 → 删除源 → 建 Junction。
//! 通过 Progress 事件向 GUI 报告，全程在后台线程执行，不阻塞界面。

#![cfg(target_os = "windows")]

use std::fs;
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Storage::FileSystem::{GetVolumePathNameW, MoveFileExW, MOVEFILE_REPLACE_EXISTING};

use crate::junction;
use crate::processes;

#[derive(Clone, Debug)]
pub enum Phase {
    Scan,
    Copy,
    Verify,
    RemoveSource,
    Link,
    Done,
    Failed(String),
}

impl Phase {
    pub fn label(&self) -> String {
        match self {
            Phase::Scan => "扫描文件".into(),
            Phase::Copy => "复制数据".into(),
            Phase::Verify => "校验数据".into(),
            Phase::RemoveSource => "清理源目录".into(),
            Phase::Link => "创建链接".into(),
            Phase::Done => "完成".into(),
            Phase::Failed(e) => format!("失败：{e}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub phase: Phase,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_file: String,
    pub speed: f64,
    pub eta_secs: Option<u64>,
}

fn emit(tx: &Sender<Progress>, phase: Phase, f: u64, ft: u64, b: u64, bt: u64, file: &str, started: Instant) {
    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    let speed = b as f64 / elapsed;
    let eta = if speed > 0.0 && bt > b {
        Some(((bt - b) as f64 / speed) as u64)
    } else {
        None
    };
    let _ = tx.send(Progress {
        phase, files_done: f, files_total: ft, bytes_done: b, bytes_total: bt,
        current_file: file.to_string(), speed, eta_secs: eta,
    });
}

#[derive(Clone)]
pub struct MigrateTask {
    pub source: PathBuf,
    pub target: PathBuf,
}

#[derive(Clone)]
struct FileJob {
    from: PathBuf,
    size: u64,
}

fn same_volume(a: &Path, b: &Path) -> bool {
    fn vol(p: &Path) -> Option<String> {
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut buf = vec![0u16; 260];
        let ok = unsafe { GetVolumePathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if ok == 0 { return None }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]).to_uppercase())
    }
    match (vol(a), vol(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn scan_dir(root: &Path) -> std::io::Result<Vec<FileJob>> {
    let mut jobs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let path = e.path();
            let ft = e.file_type()?;
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                jobs.push(FileJob { from: path, size: e.metadata()?.len() });
            }
        }
    }
    Ok(jobs)
}

pub fn precheck(task: &MigrateTask) -> Result<(), String> {
    // 第一道：路径规格（盘符根、系统目录、非本机 NTFS 固定磁盘）
    crate::validate::validate_source(&task.source)?;
    crate::validate::validate_target(&task.target)?;
    if !junction::is_dir(&task.source) {
        return Err("源目录不存在或不是文件夹。".into());
    }
    if junction::is_reparse_point(&task.source) {
        return Err("源目录本身是链接点，不能再次迁移，请先删除该链接。".into());
    }
    if task.target == task.source {
        return Err("源目录和目标目录不能相同。".into());
    }
    let s = task.source.to_string_lossy().to_lowercase();
    let t = task.target.to_string_lossy().to_lowercase();
    if t.starts_with(&s) {
        return Err("目标目录不能位于源目录内部（会造成自我嵌套）。".into());
    }
    if junction::exists(&task.target) {
        return Err(format!("目标位置已存在：{}，请换一个空位置。", task.target.display()));
    }
    if task.source.parent().is_none() {
        return Err("源目录必须是某个父目录下的子文件夹。".into());
    }
    Ok(())
}

/// 在后台线程执行迁移，持续通过 tx 报告进度。
pub fn start(task: MigrateTask, tx: Sender<Progress>) {
    thread::spawn(move || {
        let t0 = Instant::now();
        if let Err(e) = precheck(&task) {
            emit(&tx, Phase::Failed(e), 0, 0, 0, 0, "", t0);
            return;
        }

        emit(&tx, Phase::Scan, 0, 0, 0, 0, "正在统计文件…", t0);
        let jobs = match scan_dir(&task.source) {
            Ok(j) => j,
            Err(e) => { emit(&tx, Phase::Failed(format!("扫描失败：{e}")), 0, 0, 0, 0, "", t0); return }
        };
        let ft = jobs.len() as u64;
        let bt: u64 = jobs.iter().map(|j| j.size).sum();

        let cross = !same_volume(&task.source, &task.target);
        if !cross {
            emit(&tx, Phase::Copy, 0, ft, 0, bt, "同卷移动（瞬时）…", t0);
            let ok = unsafe {
                MoveFileExW(
                    wide(&task.source),
                    wide(&task.target),
                    MOVEFILE_REPLACE_EXISTING,
                )
            };
            if ok == 0 {
                let e = format!("移动失败：Windows 错误码 {}", unsafe { GetLastError() });
                emit(&tx, Phase::Failed(e), 0, ft, 0, bt, "", t0);
                return;
            }
            let name = task.source.display().to_string();
            emit(&tx, Phase::Copy, ft, ft, bt, bt, &name, t0);
        } else if let Err(e) = copy_parallel(&task, &jobs, &tx, t0, ft, bt) {
            emit(&tx, Phase::Failed(e), 0, ft, 0, bt, "", t0);
            return;
        }

        emit(&tx, Phase::Verify, ft, ft, bt, bt, "校验文件…", t0);
        match verify(&task, ft, bt) {
            Ok(true) => {}
            Ok(false) => {
                emit(&tx, Phase::Failed("校验失败：目标文件数或大小不一致，源目录已保留，请人工核对。".into()), ft, ft, bt, bt, "", t0);
                return;
            }
            Err(e) => {
                emit(&tx, Phase::Failed(format!("校验出错：{e}")), ft, ft, bt, bt, "", t0);
                return;
            }
        }

        if cross {
            emit(&tx, Phase::RemoveSource, ft, ft, bt, bt, "清理源目录…", t0);
            if let Err(e) = fs::remove_dir_all(&task.source) {
                let locked = processes::find_locked_files(&task.source);
                let hint = if locked.is_empty() {
                    String::new()
                } else {
                    let shown: Vec<String> = locked.iter().take(3).map(|p| p.display().to_string()).collect();
                    let more = if locked.len() > 3 { format!(" 等 {} 项", locked.len()) } else { String::new() };
                    format!("；被占用或拒绝删除：{}{}", shown.join("、"), more)
                };
                emit(&tx, Phase::Failed(format!("源目录清理失败（数据已安全在目标）：{e}{hint}")), ft, ft, bt, bt, "", t0);
                return;
            }
        }

        emit(&tx, Phase::Link, ft, ft, bt, bt, "创建目录联接…", t0);
        if let Err(e) = junction::create(&task.source, &task.target) {
            emit(&tx, Phase::Failed(format!("创建链接失败，数据已在目标位置，可手动重建链接：{e}")), ft, ft, bt, bt, "", t0);
            return;
        }

        emit(&tx, Phase::Done, ft, ft, bt, bt, "完成", t0);
    });
}

/// 泄露一个宽字符串并交给 Win32 使用（调用期间有效，进程生命周期内可接受）。
fn wide(p: &Path) -> *const u16 {
    let v: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let ptr = v.as_ptr();
    std::mem::forget(v);
    ptr
}

fn copy_parallel(
    task: &MigrateTask,
    jobs: &[FileJob],
    tx: &Sender<Progress>,
    t0: Instant,
    ft: u64,
    bt: u64,
) -> Result<(), String> {
    fs::create_dir_all(&task.target).map_err(|e| format!("创建目标目录失败：{e}"))?;
    let done_b = Arc::new(AtomicU64::new(0));
    let done_f = Arc::new(AtomicU64::new(0));
    let queue = Arc::new(Mutex::new(jobs.to_vec()));
    let t0 = Arc::new(t0);
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);

    let mut handles = Vec::new();
    for _ in 0..workers {
        let queue = Arc::clone(&queue);
        let done_b = Arc::clone(&done_b);
        let done_f = Arc::clone(&done_f);
        let tx = tx.clone();
        let t0 = Arc::clone(&t0);
        let source = task.source.clone();
        let target = task.target.clone();
        handles.push(thread::spawn(move || -> Result<(), String> {
            loop {
                let job = { queue.lock().map_err(|e| e.to_string())?.pop() };
                let Some(job) = job else { break };
                let rel = job.from.strip_prefix(&source).unwrap_or(&job.from);
                let dst = target.join(rel);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut src = fs::File::open(&job.from)
                    .map_err(|e| format!("打开 {} 失败：{e}", job.from.display()))?;
                let mut out = fs::File::create(&dst)
                    .map_err(|e| format!("创建 {} 失败：{e}", dst.display()))?;
                let mut buf = vec![0u8; 1024 * 1024];
                loop {
                    let n = std::io::Read::read(&mut src, &mut buf).map_err(|e| e.to_string())?;
                    if n == 0 { break }
                    out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                }
                out.flush().map_err(|e| e.to_string())?;
                let b = done_b.fetch_add(job.size, Ordering::Relaxed);
                let f = done_f.fetch_add(1, Ordering::Relaxed);
                let name = job.from.display().to_string();
                emit(&tx, Phase::Copy, f, ft, b, bt, &name, *t0);
            }
            Ok(())
        }));
    }
    for h in handles {
        match h.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("复制线程异常退出".into()),
        }
    }
    Ok(())
}

fn verify(task: &MigrateTask, expected_files: u64, expected_bytes: u64) -> std::io::Result<bool> {
    let jobs = scan_dir(&task.target)?;
    Ok(jobs.len() as u64 == expected_files && jobs.iter().map(|j| j.size).sum::<u64>() == expected_bytes)
}
