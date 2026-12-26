//! Build script of the three programs: the icon and the details that Windows
//! shows for an `.exe` (Explorer, Task Manager).

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../windows-details.rs");
    if std::env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    let (name, icon) = match std::env::var("CARGO_PKG_NAME")?.as_str() {
        "peekture-capture-app" => ("Peekture Capture", "peekture-capture.ico"),
        "peekture-cli" => ("Peekture command line", "peekture.ico"),
        _ => ("Peekture", "peekture.ico"),
    };
    let icon = format!("../../assets/{icon}");
    println!("cargo:rerun-if-changed={icon}");
    let author = std::env::var("CARGO_PKG_AUTHORS")?;
    winresource::WindowsResource::new()
        .set_icon(&icon)
        .set("ProductName", "Peekture")
        .set("FileDescription", name)
        .set("CompanyName", &author)
        .set("LegalCopyright", &format!("Copyright (c) 2026 {author}"))
        .compile()?;
    Ok(())
}
