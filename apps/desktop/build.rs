fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/bizhi.ico");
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
            .join("assets/bizhi.ico");
        let resource = out.join("bizhi.rc");
        let compiled = out.join("bizhi.res");
        std::fs::copy(&icon, out.join("bizhi.ico")).unwrap();
        std::fs::write(&resource, "1 ICON \"bizhi.ico\"\n").unwrap();
        let status = std::process::Command::new("rc.exe")
            .current_dir(&out)
            .args(["/nologo", "/c65001", "/fo", "bizhi.res", "bizhi.rc"])
            .status()
            .expect("Windows SDK rc.exe is required");
        assert!(status.success(), "Failed to compile application icon");
        println!("cargo:rustc-link-arg={}", compiled.display());
    }
}
