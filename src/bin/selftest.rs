//! 核心逻辑自测：直接调用 junction / migrate 模块，验证端到端流程。
//! 仅用于本地验证，不属于发布程序。

#[path = "../junction.rs"]
mod junction;
#[path = "../migrate.rs"]
#[allow(dead_code)]
mod migrate;
// selftest 只跑迁移端到端流程；migrate.rs 依赖 processes::find_locked_files，
// 其余检测接口不参与自测，允许未使用以避免噪音警告。
#[path = "../processes.rs"]
#[allow(dead_code)]
mod processes;
#[path = "../validate.rs"]
mod validate;

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;

fn main() {
    let base = PathBuf::from(r"E:\dirlink\testdata");
    let src = base.join("src");
    let dst = base.join("dst");

    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), b"hello-dirlink").unwrap();
    fs::write(src.join("sub").join("b.txt"), b"world-dirlink").unwrap();
    println!("[1] 测试数据已建立: {}", src.display());

    assert!(junction::is_dir(&src), "源应是目录");
    assert!(!junction::exists(&dst), "目标初始应不存在");

    // 迁移：后台线程执行，等待完成
    let (tx, rx) = mpsc::channel();
    migrate::start(
        migrate::MigrateTask { source: src.clone(), target: dst.clone() },
        tx,
    );
    let mut last = String::new();
    let mut ok = false;
    for p in rx {
        last = p.phase.label();
        match p.phase {
            migrate::Phase::Done => { ok = true; break }
            migrate::Phase::Failed(e) => { panic!("迁移失败: {e}") }
            _ => {}
        }
    }
    println!("[2] 迁移阶段: {last}");
    assert!(ok, "迁移应成功");

    // 源位置现在应是 Junction，指向目标
    assert!(junction::is_reparse_point(&src), "源应变成重解析点");
    let target = junction::read_target(&src).expect("应能读取链接目标");
    assert_eq!(target, dst, "链接目标应等于目标目录");
    println!("[3] Junction 建立成功: {} -> {}", src.display(), target.display());

    // 数据完整
    assert_eq!(fs::read_to_string(src.join("a.txt")).unwrap(), "hello-dirlink");
    assert_eq!(fs::read_to_string(src.join("sub").join("b.txt")).unwrap(), "world-dirlink");
    println!("[4] 数据完整（经链接读取正常）");

    // 安全删除链接：即使目标里的文件正被打开占用，也只删链接，目标数据必须保留
    let _held = fs::File::open(dst.join("a.txt")).unwrap();
    let removed = junction::remove(&src).expect("删除链接应成功（目标文件被占用时也应可删链接）");
    assert_eq!(removed, dst);
    assert!(!junction::exists(&src), "链接应被删除");
    assert!(fs::read_to_string(dst.join("a.txt")).unwrap() == "hello-dirlink", "目标数据必须保留");
    println!("[5] 链接已删除，目标数据完整保留（安全边界验证通过）");

    // 防护：不能删除普通目录
    let plain = base.join("plain");
    fs::create_dir_all(&plain).unwrap();
    assert!(junction::remove(&plain).is_err(), "拒绝删除普通目录");
    println!("[6] 拒绝删除普通目录（防误删验证通过）");

    println!("\n=== ALL SELFTESTS PASSED ===");

    let _ = fs::remove_dir_all(&base);
}
