const COMMANDS: &[&str] = &["startDiscovery", "listSessions"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
