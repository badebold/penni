use std::{
    env,
    path::{Path, PathBuf},
};

use resvg::render;
use tiny_skia::Pixmap;
use usvg::{Options, Tree};

fn main() {
    println!("cargo:rerun-if-changed=../penni-server/src");
    let app_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));

    // Note: penni-app depends on penni-server as a library, so cargo compiles
    // penni-server (and runs its build.rs, which builds the client WASM) as a
    // normal dependency before this build.rs runs. We must NOT spawn a nested
    // `cargo build` here: the parent cargo holds the target-dir lock, so the
    // child would deadlock on "Blocking waiting for file lock on build directory".

    let icons_dir = app_dir.join("icons");
    let icon_png = icons_dir.join("icon.png");

    if !icon_png.exists() {
        std::fs::create_dir_all(&icons_dir).expect("failed to create icons dir");
        generate_icon_png(&icon_png).expect("failed to generate icon.png from icon.svg");
    }

    tauri_build::build()
}

fn generate_icon_png(icon_png: &Path) -> Result<(), Box<dyn std::error::Error>> {
    const SIZE: u32 = 512;
    let svg_data = include_bytes!("../penni-client/dist/icon.svg");
    let rtree = Tree::from_data(svg_data, &Options::default())?;
    let mut pixmap = Pixmap::new(SIZE, SIZE).ok_or("Failed to create pixmap")?;
    let svg_size = rtree.size();
    let scale_x = SIZE as f32 / svg_size.width();
    let scale_y = SIZE as f32 / svg_size.height();
    let transform = tiny_skia::Transform::from_scale(scale_x, scale_y);
    render(&rtree, transform, &mut pixmap.as_mut());
    pixmap.save_png(icon_png)?;
    Ok(())
}
