fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/meowload.rc");
        println!("cargo:rerun-if-changed=assets/icons/icon.ico");
        embed_resource::compile("assets/meowload.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed MeowLoad's Windows icon");
    }
}
