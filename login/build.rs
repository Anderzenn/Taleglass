fn main() {
    // Give the Windows program an icon and version details.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../assets/taleglass.ico");
        res.set("ProductName", "Taleglass");
        res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        res.set("FileDescription", "Taleglass sign-in window");
        res.set("CompanyName", "Anderzenn");
        res.set("LegalCopyright", "Anderzenn. Not affiliated with Amazon or Audible.");
        res.set("OriginalFilename", "taleglass-login.exe");
        res.set("InternalName", "taleglass-login");
        if let Err(e) = res.compile() {
            println!("cargo:warning=couldn't add the Windows icon: {e}");
        }
    }
}
