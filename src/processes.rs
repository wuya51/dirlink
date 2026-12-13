//! 进程占用检测：用 Windows Restart Manager 找出正在占用源目录内文件的进程。
//! Restart Manager 是 Windows 官方用于"哪些程序锁定了这些文件"的机制，比遍历句柄更可靠。

#![cfg(target_os = "windows")]

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows_sys::Win32::System::RestartManager::{
    RmEndSession, RmGetList, RmRegisterResources, RmStartSession, RM_PROCESS_INFO,
};

#[derive(Clone, Debug)]
pub struct OccupyingProcess {
    pub pid: u32,
    pub name: String,
}

/// 检测占用指定目录下文件的进程列表。
/// 传入目录本身即可：Restart Manager 会递归检查目录内所有被打开的文件。
pub fn find_occupants(dir: &Path) -> Vec<OccupyingProcess> {
    let mut session: u32 = 0;
    let mut key = [0u16; 32];
    unsafe {
        let rc = RmStartSession(&mut session, 0, key.as_mut_ptr());
        if rc != 0 { return Vec::new() }
    }

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let paths: [windows_sys::core::PCWSTR; 1] = [wide.as_ptr()];
    let reg = unsafe {
        RmRegisterResources(session, 1, paths.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null())
    };

    let mut result = Vec::new();
    if reg == 0 {
        let mut needed: u32 = 0;
        let mut count: u32 = 0;
        let mut reboot = 0u32;
        // 第一次调用取数量
        unsafe { RmGetList(session, &mut needed, &mut count, std::ptr::null_mut(), &mut reboot) };
        if needed > 0 {
            let mut buf: Vec<RM_PROCESS_INFO> = vec![unsafe { std::mem::zeroed() }; needed as usize];
            count = needed;
            let rc = unsafe {
                RmGetList(session, &mut needed, &mut count, buf.as_mut_ptr(), &mut reboot)
            };
            if rc == 0 {
                for info in buf.iter().take(count as usize) {
                    let pid = info.Process.dwProcessId;
                    // 排除自己（DirLink 自身不占用源目录）
                    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
                        continue;
                    }
                    let name = wchars_to_string(&info.strAppName);
                    result.push(OccupyingProcess { pid, name: if name.is_empty() { format!("进程 {pid}") } else { name } });
                }
            }
        }
    }
    unsafe { RmEndSession(session) };
    result
}

fn wchars_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    OsString::from_wide(&buf[..len]).to_string_lossy().into_owned()
}

/// 强制结束一个进程。返回是否成功。
/// 仅当用户明确勾选"强制关闭"时才会调用；不主动结束任何进程。
pub fn terminate(pid: u32) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() { return false }
        let ok = TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        ok
    }
}
