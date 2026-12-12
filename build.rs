fn main() {
    // Windows: embed the app icon and version info into Still.exe.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/Still.ico")
            .set("FileDescription", "Still - System Care")
            .set("ProductName", "Still");
        res.compile().expect("embedding Windows icon");
    }
    println!("cargo:rerun-if-changed=assets/Still.ico");
}
