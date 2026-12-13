//! 路径规格校验：源目录与目标位置必须满足的安全条件。
//!
//! 这是第一道防线，在用户输入时就拦截危险路径（磁盘根目录、系统目录、
//! 非本机固定 NTFS 磁盘），避免走到迁移阶段才失败或造成破坏。
//! 第二道防线在 migrate::precheck。

use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};

/// DRIVE_FIXED = 3（windows-sys 未在此 feature 暴露该常量，直接用数值）
const DRIVE_FIXED: u32 = 3;

/// 规范化路径用于比较：小写、斜杠统一、去尾随反斜杠。
fn normalize(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

/// 取盘符根，如 C:\。非绝对路径返回 None。
fn volume_root(path: &Path) -> Option<String> {
    let s = path.to_string_lossy().replace('/', "\\");
    let mut it = s.chars();
    let drive = it.next()?;
    if !drive.is_ascii_alphabetic() || it.next() != Some(':') { return None }
    Some(format!("{}:\\", drive.to_ascii_uppercase()))
}

/// 去掉盘符后的相对路径（小写）。
fn relative(path: &Path) -> Option<String> {
    let s = normalize(path);
    if s.len() < 3 { return None }
    Some(s[3..].to_string())
}

/// 禁止操作的系统目录：精确命中或整棵子树都不允许。
fn forbidden(rel: &str) -> Option<&'static str> {
    const EXACT: &[&str] = &[
        "windows", "program files", "program files (x86)", "programdata",
        "users", "$recycle.bin", "system volume information", "recovery",
        "perflogs", "documents and settings",
    ];
    const SUBTREE: &[&str] = &[
        "windows\\", "programdata\\", "$recycle.bin\\",
        "system volume information\\", "recovery\\", "perflogs\\",
    ];
    for p in EXACT { if rel == *p { return Some(p) } }
    for p in SUBTREE { if rel.starts_with(p) { return Some(p) } }
    None
}

/// 校验磁盘：必须是本机固定磁盘 + NTFS 文件系统。
/// Junction 的重解析点只能建在 NTFS 上，网络盘/可移动盘/光盘一律不行。
fn check_volume(path: &Path, what: &str) -> Result<(), String> {
    let root = volume_root(path).ok_or_else(|| {
        format!("{what}必须是本机磁盘上的绝对路径（例如 D:\\Moved\\App），不能是网络路径或相对路径。")
    })?;
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let drive_type = GetDriveTypeW(wide.as_ptr());
        if drive_type != DRIVE_FIXED {
            return Err(format!(
                "{what}所在磁盘不是本机固定磁盘（类型 {drive_type}）。Junction 不支持网络盘、U 盘、光盘。"
            ));
        }
        let mut fs = [0u16; 16];
        let ok = GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(), 0,
            std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(),
            fs.as_mut_ptr(), fs.len() as u32,
        );
        if ok == 0 {
            return Err(format!("无法读取{what}所在磁盘的文件系统信息，请确认路径有效。"));
        }
        let len = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
        let name = String::from_utf16_lossy(&fs[..len]);
        if !name.eq_ignore_ascii_case("ntfs") {
            return Err(format!(
                "{what}所在磁盘的文件系统是 {name}，不是 NTFS，无法创建目录联接。"
            ));
        }
    }
    Ok(())
}

fn check_common(path: &Path, what: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{what}必须是绝对路径。"));
    }
    let n = normalize(path);
    // 盘符根目录：规范化后只剩 "c:"
    if n.len() <= 2 {
        return Err(format!("{what}不能是磁盘根目录，必须选择磁盘下的某个具体文件夹。"));
    }
    let rel = relative(path).ok_or_else(|| format!("{what}路径格式不正确。"))?;
    if let Some(p) = forbidden(&rel) {
        return Err(format!("{what}位于系统关键目录（{p}）下，禁止操作，否则可能破坏系统。"));
    }
    // 盘符下至少两级：避免把整个用户目录或应用根直接搬走
    let depth = rel.split('\\').filter(|s| !s.is_empty()).count();
    if depth < 2 {
        return Err(format!("{what}层级太浅，请指定更具体的子文件夹（盘符下至少两级目录）。"));
    }
    check_volume(path, what)
}

/// 源目录规格校验。
pub fn validate_source(path: &Path) -> Result<(), String> {
    check_common(path, "源目录")
}

/// 目标位置规格校验。
pub fn validate_target(path: &Path) -> Result<(), String> {
    check_common(path, "目标位置")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_root_and_system() {
        assert!(validate_source(Path::new("C:\\")).is_err());
        assert!(validate_source(Path::new("C:\\Windows")).is_err());
        assert!(validate_source(Path::new("C:\\Program Files")).is_err());
        assert!(validate_source(Path::new("C:\\ProgramData\\foo\\bar")).is_err());
    }

    #[test]
    fn accepts_normal_app_dir() {
        // 只测结构校验，不测磁盘类型
        let rel = relative(Path::new("C:\\Users\\me\\AppData\\Local\\SomeApp")).unwrap();
        assert!(forbidden(&rel).is_none());
        assert_eq!(rel.split('\\').count(), 5);
    }
}
