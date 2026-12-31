//! 构建脚本：在 Windows 平台使用 `windres` 编译嵌入应用多分辨率 `.ico` 图标、DPI 清单与中文版本元数据。

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=plume-app.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/plume-office.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("缺少 OUT_DIR"));
    let rc_path = manifest_dir.join("plume-app.rc");
    let obj_path = out_dir.join("plume_app_res.o");

    let status = Command::new("windres")
        .arg("-c")
        .arg("65001")
        .arg("-I")
        .arg(&manifest_dir)
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&obj_path)
        .arg("-O")
        .arg("coff")
        .status()
        .expect("调用 windres 编译 Windows 图标与版本资源失败");

    assert!(status.success(), "windres 编译 plume-app.rc 返回非零状态码");
    println!("cargo:rustc-link-arg-bin=plume-app={}", obj_path.display());
}
