use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn main() {
    let server_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let workspace_root = server_dir
        .parent()
        .map(PathBuf::from)
        .expect("failed to resolve workspace root from server crate dir");

    let client_dir = workspace_root.join("penni-client");
    let dist_dir = client_dir.join("dist");
    let pkg_dir = dist_dir.join("pkg");

    println!(
        "cargo:rerun-if-changed={}",
        client_dir.join("src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        client_dir.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        dist_dir.join("index.html").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        dist_dir.join("audio-engine.js").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        dist_dir.join("audio-worklet.js").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("Cargo.lock").display()
    );

    if !dist_dir.exists() {
        std::fs::create_dir_all(&dist_dir).expect("failed to create client/dist dir");
    }

    if client_needs_rebuild(&client_dir, &pkg_dir) {
        let host = env::var("HOST").unwrap_or_default();
        let target = env::var("TARGET").unwrap_or_default();
        if host != target {
            panic!(
                "embedded Penni client is stale while cross-compiling ({host} -> {target}); run `cargo build -p penni-server` on the host first"
            );
        }
        build_client(&client_dir, &pkg_dir);
    }

    let fonts_dir = dist_dir
        .join("assets")
        .join("fonts")
        .join("ubuntu-nerd-font");
    if !fonts_dir.exists() {
        download_fonts(&fonts_dir);
    }
}

fn pkg_has_expected_outputs(pkg_dir: &Path) -> bool {
    let js_ok = pkg_dir.join("penni_client.js").is_file();
    let wasm_ok = pkg_dir.join("penni_client_bg.wasm").is_file();
    js_ok && wasm_ok
}

fn client_needs_rebuild(client_dir: &Path, pkg_dir: &Path) -> bool {
    if !pkg_has_expected_outputs(pkg_dir) {
        return true;
    }

    let outputs_modified = [
        pkg_dir.join("penni_client.js"),
        pkg_dir.join("penni_client_bg.wasm"),
    ]
    .into_iter()
    .filter_map(|path| fs::metadata(path).ok()?.modified().ok())
    .min();
    let Some(outputs_modified) = outputs_modified else {
        return true;
    };

    let mut inputs = Vec::new();
    collect_files(&client_dir.join("src"), &mut inputs);
    inputs.push(client_dir.join("Cargo.toml"));
    inputs.push(client_dir.join("../Cargo.toml"));
    inputs.push(client_dir.join("../Cargo.lock"));

    inputs.into_iter().any(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .map(|modified| modified > outputs_modified)
            .unwrap_or(false)
    })
}

fn collect_files(path: &Path, files: &mut Vec<PathBuf>) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    if metadata.is_file() {
        files.push(path.to_path_buf());
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        collect_files(&entry.path(), files);
    }
}

fn build_client(client_dir: &Path, pkg_dir: &Path) {
    if let Some(parent) = pkg_dir.parent()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent).expect("failed to create client/dist dir");
    }

    // This build script runs *inside* a `cargo build` that holds a lock on the
    // workspace `target/<profile>/` directory. wasm-pack shells out to a nested
    // `cargo build`; if it used the same target dir it would block forever
    // waiting for that lock — a deadlock (the outer build can't finish until this
    // script returns). Give the nested build its own target dir to avoid it.
    let wasm_target_dir = client_dir.join("target");

    let status = Command::new("wasm-pack")
        .current_dir(client_dir)
        .env("CARGO_TARGET_DIR", &wasm_target_dir)
        .args(["build", "--release", "--target", "web", "--out-dir"])
        .arg(pkg_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .expect("failed to spawn wasm-pack to build client");

    if !status.success() {
        panic!("failed to build client (exit {status})");
    }

    if !pkg_has_expected_outputs(pkg_dir) {
        panic!(
            "client build finished but expected outputs are missing in {}",
            pkg_dir.display()
        );
    }
}

fn download_fonts(font_dir: &Path) {
    std::fs::create_dir_all(font_dir).expect("failed to create font dir");
    let regular_url = "https://github.com/ryanoasis/nerd-fonts/raw/master/patched-fonts/Ubuntu/Regular/UbuntuNerdFont-Regular.ttf";
    let bold_url = "https://github.com/ryanoasis/nerd-fonts/raw/master/patched-fonts/Ubuntu/Bold/UbuntuNerdFont-Bold.ttf";
    let regular_ttf = font_dir.join("UbuntuNerdFont-Regular.ttf");
    let bold_ttf = font_dir.join("UbuntuNerdFont-Bold.ttf");
    if !regular_ttf.exists() {
        download_file(regular_url, &regular_ttf);
    }
    if !bold_ttf.exists() {
        download_file(bold_url, &bold_ttf);
    }
}

fn download_file(url: &str, dst: &Path) {
    let status = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(dst)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn curl to download {}: {e}", url));

    if !status.success() {
        panic!("failed to download {} (exit {status})", url);
    }
}
