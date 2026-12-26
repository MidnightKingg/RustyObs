#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    // Windows' own files are taken from Windows, and not from beside the setup, where downloads are.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    println!("cargo:rerun-if-changed=../../assets/logo.ico");
    println!("cargo:rerun-if-changed=../app/app.manifest");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../assets/logo.ico").set_manifest_file("../app/app.manifest");
    resource.set("ProductName", "Umbercast").set("FileDescription", "Umbercast Setup").set("LegalCopyright", "GPL-3.0-only");
    resource.compile().expect("the icon goes into the setup");
}
