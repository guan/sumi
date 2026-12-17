/// GPUI uses the icon with ID 1 for the window, and Windows shows it for the file.
fn main() {
    println!("cargo:rerun-if-changed=assets/sumi.rc");
    println!("cargo:rerun-if-changed=assets/sumi.ico");
    #[cfg(windows)]
    embed_resource::compile("assets/sumi.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("could not embed the icon");
}
