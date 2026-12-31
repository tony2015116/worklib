fn main() {
    println!("cargo:rerun-if-changed=assets");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icon.ico").set_manifest_file("assets/app.manifest");
    r.set("ProductName", "工作文件管理").set("FileDescription", "工作文件管理");
    r.set_language(0x0804);
    r.compile().expect("写入图标和程序信息失败");
}
