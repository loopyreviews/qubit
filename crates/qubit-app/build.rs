//! Windows: give Qubit.exe its icon (gpui loads the window icon from resource 1) and the version
//! shown in Explorer's properties.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/Qubit.ico");
    println!("cargo:rerun-if-changed=../../VERSION");
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            res.set_icon_with_id("../../assets/Qubit.ico", "1");
            res.set("ProductName", "Qubit");
            res.set("FileDescription", "Qubit");
            res.set("CompanyName", "Loopy");
            res.set("LegalCopyright", "Loopy");
            if let Err(e) = res.compile() {
                println!("cargo:warning=Windows resources not embedded: {e}");
            }
        }
    }
}
