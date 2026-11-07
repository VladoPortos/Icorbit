fn main() {
    println!("cargo:rerun-if-changed=orbit.rc");
    println!("cargo:rerun-if-changed=orbit.manifest");
    println!("cargo:rerun-if-changed=assets/orbit.ico");
    embed_resource::compile("orbit.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile Windows resources");
}
