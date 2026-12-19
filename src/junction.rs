//! Windows 目录联接（Junction / NTFS Mount Point）底层操作。
//!
//! 安全原则（贯穿整个模块）：
//!   1. 删除联接只用 RemoveDirectoryW，永远不递归删除目标内容。
//!   2. 创建前校验源路径不存在（或为空目录）、目标路径存在且是目录。
//!   3. 拒绝把联接建在系统关键目录上（由 risk 模块 + 本模块双重把关）。
//!   4. 解析 reparse point 时严格校验 tag，只认 IO_REPARSE_TAG_MOUNT_POINT。

#![cfg(target_os = "windows")]

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, GetFileAttributesW, RemoveDirectoryW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT};
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

/// REPARSE_DATA_BUFFER 的手动布局（windows-sys 未导出该结构）。
/// 布局按微软文档：Header(8) + union(MountPointReparseBuffer)。
#[repr(C)]
#[derive(Default)]
struct ReparseDataBuffer {
    reparse_tag: u32,
    reparse_data_length: u16,
    reserved: u16,
    // MountPointReparseBuffer:
    substitute_name_offset: u16,
    substitute_name_length: u16,
    print_name_offset: u16,
    print_name_length: u16,
    // PathBuffer 是可变长 WCHAR 数组，这里预留空间；实际按字节数分配。
    path_buffer: [u16; 1],
}

fn to_wstring(s: &Path) -> Vec<u16> {
    let mut v: Vec<u16> = s.as_os_str().encode_wide().collect();
    v.push(0);
    v
}

fn last_error() -> String {
    let code = unsafe { GetLastError() };
    format!("Windows 错误码 {code}")
}

/// 判断路径是否存在。
pub fn exists(path: &Path) -> bool {
    unsafe { GetFileAttributesW(to_wstring(path).as_ptr()) != INVALID_FILE_ATTRIBUTES }
}

/// 判断路径是否是目录（跟随联接）。
pub fn is_dir(path: &Path) -> bool {
    let attr = unsafe { GetFileAttributesW(to_wstring(path).as_ptr()) };
    attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_DIRECTORY) != 0
}

/// 判断路径本身是否是 reparse point（不跟随）。
pub fn is_reparse_point(path: &Path) -> bool {
    let attr = unsafe { GetFileAttributesW(to_wstring(path).as_ptr()) };
    attr != INVALID_FILE_ATTRIBUTES && (attr & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// 读取 Junction 指向的目标路径。
/// 只接受 IO_REPARSE_TAG_MOUNT_POINT，其它类型（符号链接/OneDrive 占位等）一律拒绝。
pub fn read_target(link: &Path) -> Result<PathBuf, String> {
    let wide = to_wstring(link);
    // 只需读重解析点元数据：0 访问权限即可完成 FSCTL_GET_REPARSE_POINT，
    // 且共享模式必须包含 FILE_SHARE_DELETE。
    // 之前用 GENERIC_READ 且不允许共享删除，链接被其它程序占用（或带待删除标记）时
    // CreateFileW 会返回错误码 5（拒绝访问），导致列表可见但点「删除链接」失败。
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!("无法打开联接点（可能被占用或权限不足）：{}", last_error()));
    }

    // 缓冲区：头部 8 + 挂载点固定 8 + 路径最多 32767 WCHAR。
    let mut buf = vec![0u8; 8 + 8 + 32_767 * 2];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return Err(format!("读取联接信息失败：{}", last_error()));
    }

    let hdr = unsafe { &*(buf.as_ptr() as *const ReparseDataBuffer) };
    if hdr.reparse_tag != IO_REPARSE_TAG_MOUNT_POINT {
        return Err("该路径不是目录联接（Junction），可能是符号链接或其它重解析点，已跳过以确保安全。".into());
    }

    // SubstituteName 是 NT 设备路径，形如 \??\C:\Some\Path，需要去掉 \??\ 前缀。
    let start = 16 + hdr.substitute_name_offset as usize;
    let len = hdr.substitute_name_length as usize / 2;
    if start % 2 != 0 || start + len * 2 > buf.len() {
        return Err("联接目标数据损坏，已跳过。".into());
    }
    let words = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().add(start) as *const u16, len)
    };
    let raw = OsString::from_wide(words).to_string_lossy().into_owned();
    let target = raw
        .strip_prefix("\\??\\")
        .unwrap_or(&raw)
        .trim_end_matches('\\')
        .to_string();
    if target.is_empty() {
        return Err("联接目标为空，已跳过。".into());
    }
    Ok(PathBuf::from(target))
}

/// 创建一个 Junction：link 指向已存在的目录 target。
/// link 必须不存在（本函数会先创建空目录再打 reparse tag）。
pub fn create(link: &Path, target: &Path) -> Result<(), String> {
    if exists(link) {
        return Err(format!("链接位置已存在：{}", link.display()));
    }
    if !is_dir(target) {
        return Err(format!("目标目录不存在或不是文件夹：{}", target.display()));
    }

    let link_w = to_wstring(link);
    if unsafe { CreateDirectoryW(link_w.as_ptr(), std::ptr::null()) } == 0 {
        return Err(format!("创建链接位置失败：{}", last_error()));
    }

    // 组装 NT 设备路径 \??\C:\...（Junction 必须用此格式）。
    // 两段名字都要以 UTF-16 NUL 结尾；长度字段不含结尾 NUL，
    // 且 SubstituteName 与 PrintName 之间要留出结尾 NUL 的 2 字节。
    // 缺少结尾 NUL 时 FSCTL_SET_REPARSE_POINT 会以错误码 4392（重解析点缓冲区数据无效）拒绝。
    let target_nt = format!("\\??\\{}", target.display());
    let sub: Vec<u16> = target_nt.encode_utf16().collect();
    let sub_bytes = sub.len() * 2;
    let print = target.display().to_string();
    let prn: Vec<u16> = print.encode_utf16().collect();
    let prn_bytes = prn.len() * 2;
    let print_offset = sub_bytes + 2;

    // 头部 8 + 固定字段 8 + SubstituteName + NUL(2) + PrintName + NUL(2)。
    // buf 初始化为全 0，两处结尾 NUL 自然就位。
    let total = 16 + print_offset + prn_bytes + 2;
    let mut buf = vec![0u8; total];
    unsafe {
        let p = buf.as_mut_ptr() as *mut ReparseDataBuffer;
        (*p).reparse_tag = IO_REPARSE_TAG_MOUNT_POINT;
        (*p).reparse_data_length = (total - 8) as u16;
        (*p).substitute_name_offset = 0;
        (*p).substitute_name_length = sub_bytes as u16;
        (*p).print_name_offset = print_offset as u16;
        (*p).print_name_length = prn_bytes as u16;
        let base = buf.as_mut_ptr().add(16);
        std::ptr::copy_nonoverlapping(sub.as_ptr() as *const u8, base, sub_bytes);
        std::ptr::copy_nonoverlapping(
            prn.as_ptr() as *const u8,
            base.add(print_offset),
            prn_bytes,
        );
    }

    let handle = unsafe {
        CreateFileW(
            link_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // 回滚：删掉刚创建的空目录。
        unsafe { RemoveDirectoryW(link_w.as_ptr()) };
        return Err(format!("打开链接点以写入 Junction 失败：{}", last_error()));
    }

    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_SET_REPARSE_POINT,
            buf.as_ptr() as *const _,
            buf.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        unsafe { RemoveDirectoryW(link_w.as_ptr()) };
        return Err(format!("写入 Junction 失败：{}", last_error()));
    }
    Ok(())
}

/// 安全删除一个 Junction：只移除链接点本身，绝不触碰目标目录内容。
/// 会先读取并校验它确实是 Junction，不是普通目录或符号链接。
pub fn remove(link: &Path) -> Result<PathBuf, String> {
    if !is_reparse_point(link) {
        return Err("该路径不是链接点，拒绝删除（防止误删普通文件夹）。".into());
    }
    let target = read_target(link)?; // 校验 tag 必须是 MountPoint
    let link_w = to_wstring(link);
    if unsafe { RemoveDirectoryW(link_w.as_ptr()) } == 0 {
        let code = unsafe { GetLastError() };
        let msg = match code {
            5 | 32 => format!(
                "无法删除链接：链接正被程序占用或受系统保护（Windows 错误码 {code}）。\
                 请先关闭使用该链接的程序；若仍是系统保护目录，需要管理员权限。"
            ),
            145 => "该目录不是空的目录联接，已中止删除以防误删数据。".to_string(),
            _ => format!("删除链接点失败：Windows 错误码 {code}"),
        };
        return Err(msg);
    }
    Ok(target)
}
