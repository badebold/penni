const COMMANDS: &[&str] = &["update", "clear", "registerListener", "removeListener"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
