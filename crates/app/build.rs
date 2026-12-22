//! Gives the Windows exe its icon and version details.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "api-er")
            .set("FileDescription", "api-er")
            .compile()
            .expect("embed the Windows resources");
    }
}
