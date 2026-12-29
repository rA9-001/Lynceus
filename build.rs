/// Libraries that only some things need, such as opening a folder. Loading them on first use
/// keeps them out of the launch.
const DELAY_LOADED: [&str; 3] = ["ole32.dll", "oleaut32.dll", "shell32.dll"];

fn main() {
    println!("cargo:rerun-if-changed=res");
    winresource::WindowsResource::new()
        .set("ProductName", "Lynceus")
        .set("FileDescription", "Lynceus")
        .set("LegalCopyright", "MIT License")
        .set_icon_with_id("res/lynceus.ico", "1")
        .set_manifest_file("res/lynceus.manifest")
        .compile()
        .expect("could not compile the Windows resources");
    for dll in DELAY_LOADED {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}
