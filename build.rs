// Lægger ikon, versionsoplysninger og DPI-manifest i exe-filen.
fn main() {
    println!("cargo:rerun-if-changed=assets/AppTester.ico");
    println!("cargo:rerun-if-changed=assets/AppTester.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/AppTester.ico")
        .set_manifest_file("assets/AppTester.manifest")
        .set("ProductName", "AppTester")
        .set("FileDescription", "AppTester");
    res.compile().expect("kunne ikke lave ressourcefilen");
}
