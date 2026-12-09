fn main() {
    println!("cargo:rustc-check-cfg=cfg(embedded_ffmpeg)");
    println!("cargo:rerun-if-env-changed=DESKWEAVE_NO_EMBED_FFMPEG");
    let runtime_pack = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../.tools/ffmpeg/ffmpeg-runtime.pack.gz");
    println!("cargo:rerun-if-changed={}", runtime_pack.display());
    if std::env::var("DESKWEAVE_NO_EMBED_FFMPEG").as_deref() != Ok("1") && runtime_pack.is_file() {
        let runtime_pack = runtime_pack.canonicalize().expect("FFmpeg pack path");
        println!("cargo:rustc-cfg=embedded_ffmpeg");
        println!(
            "cargo:rustc-env=DESKWEAVE_EMBEDDED_FFMPEG={}",
            runtime_pack.display()
        );
    }
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/deskweave.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("app.manifest")
                .display()
        );
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let icon = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("assets/deskweave.ico");
        let resource = out.join("deskweave.rc");
        let compiled = out.join("deskweave.res");
        std::fs::copy(&icon, out.join("deskweave.ico")).unwrap();
        std::fs::write(&resource, "1 ICON \"deskweave.ico\"\n").unwrap();
        let status = std::process::Command::new("rc.exe")
            .current_dir(&out)
            .args(["/nologo", "/c65001", "/fo", "deskweave.res", "deskweave.rc"])
            .status()
            .expect("Windows SDK rc.exe is required");
        assert!(status.success(), "Failed to compile application icon");
        println!("cargo:rustc-link-arg={}", compiled.display());
    }
}
