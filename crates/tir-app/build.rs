// Windows: embed the Tír icon (packaging/windows/tir.ico) and a version resource (version from Cargo).
fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../packaging/windows/tir.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/windows/tir.ico")
            .set("ProductName", "Tír")
            .set("FileDescription", "Tír terrain generator")
            .set("CompanyName", "Tír contributors")
            .set("LegalCopyright", "MIT OR Apache-2.0")
            .set("OriginalFilename", "tir-app.exe")
            .set("InternalName", "tir-app");
        res.compile()
            .expect("embedding the Windows icon and version resource");
    }
}
