//! 占用检测：先用 DELETE 访问权定位锁定文件，再用 Restart Manager 反查占用进程。
//!
//! 关键坑：Restart Manager 不能把目录直接作为注册资源（本机 RmGetList 返回
//! ERROR_ACCESS_DENIED=5），必须注册具体文件路径；而全量注册大目录又极慢，
//! 所以只把探测出的锁定文件交给 Restart Manager。所有 API 返回码都显式检查，
//! 绝不把查询失败当成「无占用」。

#![cfg(target_os = "windows")]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, RM_PROCESS_INFO,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, TerminateProcess, PROCESS_TERMINATE,
};

const DELETE_ACCESS: u32 = 0x0001_0000;
const RM_BATCH: usize = 128;

#[derive(Clone, Debug)]
pub struct OccupyingProcess {
    pub pid: u32,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct Occupancy {
    pub processes: Vec<OccupyingProcess>,
    pub locked_files: Vec<PathBuf>,
    pub error: Option<String>,
}

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn collect_entries(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let path = e.path();
            if e.file_type()?.is_dir() {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    Ok(out)
}

/// 返回所有拿不到 DELETE 句柄的文件/目录（被进程占用或 ACL 拒绝删除）。
pub fn find_locked_files(dir: &Path) -> Vec<PathBuf> {
    let entries = match collect_entries(dir) {
        Ok(v) => v,
        Err(_) => return vec![dir.to_path_buf()],
    };
    entries.into_iter().filter(|p| !can_delete(p)).collect()
}

fn can_delete(p: &Path) -> bool {
    let w = wide(p);
    unsafe {
        let h = CreateFileW(
            w.as_ptr(),
            DELETE_ACCESS,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        CloseHandle(h);
        true
    }
}

/// 综合检测：锁定文件 + 占用进程；查询失败的原因不吞掉。
pub fn inspect(dir: &Path) -> Occupancy {
    let mut occ = Occupancy::default();
    let locked = find_locked_files(dir);
    if locked.is_empty() {
        return occ;
    }
    occ.locked_files = locked.clone();
    match processes_for_files(&locked) {
        Ok(ps) => occ.processes = ps,
        Err(e) => occ.error = Some(format!("占用进程查询受限：{e}；请手动关闭占用这些文件的程序后重试。")),
    }
    occ
}

fn processes_for_files(files: &[PathBuf]) -> Result<Vec<OccupyingProcess>, String> {
    let mut found: BTreeMap<u32, String> = BTreeMap::new();
    for chunk in files.chunks(RM_BATCH) {
        let wide_paths: Vec<Vec<u16>> = chunk.iter().map(|p| wide(p)).collect();
        let ptrs: Vec<*const u16> = wide_paths.iter().map(|v| v.as_ptr()).collect();
        let mut session: u32 = 0;
        let mut key = [0u16; 32];
        let rc = unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) };
        if rc != 0 {
            return Err(format!("RmStartSession 失败（错误码 {rc}）"));
        }
        let reg = unsafe {
            RmRegisterResources(
                session, ptrs.len() as u32, ptrs.as_ptr(),
                0, std::ptr::null(), 0, std::ptr::null(),
            )
        };
        if reg != 0 {
            unsafe { RmEndSession(session) };
            return Err(format!("RmRegisterResources 失败（错误码 {reg}）"));
        }
        let mut needed = 0u32;
        let mut count = 0u32;
        let mut reboot = 0u32;
        let first = unsafe { RmGetList(session, &mut needed, &mut count, std::ptr::null_mut(), &mut reboot) };
        if first != 0 && first != ERROR_MORE_DATA {
            unsafe { RmEndSession(session) };
            return Err(format!("RmGetList 失败（错误码 {first}）"));
        }
        if needed > 0 {
            let mut buf: Vec<RM_PROCESS_INFO> = vec![unsafe { std::mem::zeroed() }; needed as usize];
            count = needed;
            let rc = unsafe { RmGetList(session, &mut needed, &mut count, buf.as_mut_ptr(), &mut reboot) };
            if rc != 0 {
                unsafe { RmEndSession(session) };
                return Err(format!("RmGetList 读取进程列表失败（错误码 {rc}）"));
            }
            for info in buf.iter().take(count as usize) {
                let pid = info.Process.dwProcessId;
                if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
                    continue;
                }
                let name = wchars_to_string(&info.strAppName);
                found.entry(pid).or_insert_with(|| {
                    if name.is_empty() { format!("进程 {pid}") } else { name }
                });
            }
        }
        unsafe { RmEndSession(session) };
    }
    Ok(found.into_iter().map(|(pid, name)| OccupyingProcess { pid, name }).collect())
}

fn wchars_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len]).to_string_lossy().into_owned()
}

/// 强制结束一个进程。仅当用户明确勾选"强制关闭"时才会调用；不主动结束任何进程。
pub fn terminate(pid: u32) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() { return false }
        let ok = TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        ok
    }
}
