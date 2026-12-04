fn main() {
    #[cfg(target_os = "windows")]
    embed_resource::compile("app_icon.rc", embed_resource::NONE);
}
