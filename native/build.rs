// Gives the Windows exe its icon (the same one as the other builds).
fn main() {
    println!("cargo:rerun-if-changed=windows/app.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("windows/app.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
