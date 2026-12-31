//! 安装程序构建脚本：使用 `windres` 嵌入 Plume Office 多分辨率图标、中文版本信息与 Win11 通用控件清单。

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=plume-setup.rc");
    println!("cargo:rerun-if-changed=plume-setup.manifest");
    println!("cargo:rerun-if-changed=../../assets/brand/plume-office.ico");
    println!("cargo:rerun-if-env-changed=PLUME_PAYLOAD_ZIP");

    if let Ok(payload) = env::var("PLUME_PAYLOAD_ZIP") {
        println!("cargo:rerun-if-changed={payload}");
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("缺少 OUT_DIR"));
    let rc_path = manifest_dir.join("plume-setup.rc");
    let obj_path = out_dir.join("plume_setup_res.o");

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
        .expect("调用 windres 编译安装程序资源失败");

    assert!(status.success(), "windres 编译 plume-setup.rc 失败");
    println!("cargo:rustc-link-arg-bin=plume-setup={}", obj_path.display());
}

