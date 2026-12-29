//! Builds Macbar's icon into the exe, so File Explorer, the dock and its windows show it.

fn main() {
    println!("cargo:rerun-if-changed=macbar.rc");
    println!("cargo:rerun-if-changed=assets/macbar.ico");
    embed_resource::compile("macbar.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
