//! 安装程序构建脚本：使用 `windres` 嵌入 Plume Office 多分辨率图标、中文版本信息与 Win11 通用控件清单。
//! 在非 Release 的本地 `cargo check` 阶段，若未设置 `PLUME_PAYLOAD_ZIP` 会自动生成空占位载荷以便快速语法检查；
//! Release 正式打包阶段则强制校验 `PLUME_PAYLOAD_ZIP` 必须存在且非空，避免 CI 误打空包。

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=plume-setup.rc");
    println!("cargo:rerun-if-changed=plume-setup.manifest");
    println!("cargo:rerun-if-changed=../../assets/brand/plume-office.ico");
    println!("cargo:rerun-if-changed=../../assets/brand/plume-logo-256.png");
    println!("cargo:rerun-if-env-changed=PLUME_PAYLOAD_ZIP");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("缺少 OUT_DIR"));
    let profile = env::var("PROFILE").unwrap_or_default();

    match env::var("PLUME_PAYLOAD_ZIP") {
        Ok(payload) if !payload.trim().is_empty() => {
            println!("cargo:rerun-if-changed={payload}");
        }
        _ if profile == "release" => {
            panic!("Release 构建必须通过环境变量 PLUME_PAYLOAD_ZIP 指定有效安装载荷 ZIP 文件");
        }
        _ => {
            // 22 字节最小合法空 ZIP（仅限本地 dev/check 阶段占位，绝不用于正式发布包）
            let placeholder = out_dir.join("dev_placeholder_payload.zip");
            let empty_zip: [u8; 22] = [
                0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
            fs::write(&placeholder, empty_zip).expect("写入 dev 占位载荷失败");
            println!("cargo:rustc-env=PLUME_PAYLOAD_ZIP={}", placeholder.display());
        }
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("缺少 CARGO_MANIFEST_DIR"));
    let rc_path = manifest_dir.join("plume-setup.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res_path = out_dir.join("plume_setup_res.res");
        let status = Command::new("rc.exe")
            .arg("/nologo")
            .arg("/I")
            .arg(&manifest_dir)
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .expect("调用 rc.exe 编译安装程序资源失败");
        assert!(status.success(), "rc.exe 编译 plume-setup.rc 失败");
        println!("cargo:rustc-link-arg-bin=plume-setup={}", res_path.display());
    } else {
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
}
