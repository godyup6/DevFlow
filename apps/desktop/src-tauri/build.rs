fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_status_panel();
    }
    tauri_build::build()
}

fn build_status_panel() {
    use std::{env, path::PathBuf, process::Command};
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("不支持的 macOS 架构 {other}"),
    };
    let compiler = Command::new("xcrun")
        .args(["--find", "swiftc"])
        .output()
        .expect("请安装 Xcode 开发工具");
    assert!(compiler.status.success(), "无法定位 Swift 编译器");
    let swift = PathBuf::from(String::from_utf8(compiler.stdout).unwrap().trim());
    let libraries = swift.parent().unwrap().join("../lib/swift/macosx");
    println!("cargo:rerun-if-changed=src/StatusPanel.swift");
    let mut build = Command::new("xcrun");
    build.args(["--sdk", "macosx", "swiftc"]);
    build
        .args([
            "-target",
            &format!("{arch}-apple-macosx13.0"),
            "-emit-library",
            "-static",
            "-parse-as-library",
            "-module-name",
            "DevFlowStatus",
            "src/StatusPanel.swift",
            "-o",
        ])
        .arg(out.join("libDevFlowStatus.a"))
        .arg("-module-cache-path")
        .arg(out.join("SwiftModuleCache"));
    if env::var("PROFILE").as_deref() == Ok("release") {
        build.arg("-O");
    }
    assert!(
        build.status().expect("无法编译菜单栏").success(),
        "菜单栏编译失败"
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", libraries.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=DevFlowStatus");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
