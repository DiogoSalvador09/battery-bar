//! Embeds the app icon and version details in the exe, and turns the icons into bitmaps.

use resvg::{tiny_skia, usvg};
use std::path::Path;

/// Width and height of an icon bitmap. A multiple of 8, so rows are whole bytes.
const SIDE: u32 = 320;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/battery-bar.ico");
    println!("cargo:rerun-if-changed=assets/icons");
    icons(Path::new(&std::env::var("OUT_DIR").unwrap()));
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/battery-bar.ico");
    res.set("ProductName", "Battery Bar");
    res.set("FileDescription", "Battery Bar");
    res.compile().expect("couldn't embed the icon (is the Windows SDK installed?)");
}

/// Draws every svg at one bit per pixel and lists them as statics in icons.rs.
fn icons(out: &Path) {
    let mut code = format!("pub const SIDE: usize = {SIDE};\n");
    let mut files: Vec<_> = std::fs::read_dir("assets/icons").unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "svg")).collect();
    files.sort();
    for file in files {
        let name = file.file_stem().unwrap().to_str().unwrap();
        let tree = usvg::Tree::from_str(&std::fs::read_to_string(&file).unwrap(), &usvg::Options::default()).unwrap_or_else(|e| panic!("{name}.svg: {e}"));
        let mut pm = tiny_skia::Pixmap::new(SIDE, SIDE).unwrap();
        let size = tree.size();
        resvg::render(&tree, tiny_skia::Transform::from_scale(SIDE as f32 / size.width(), SIDE as f32 / size.height()), &mut pm.as_mut());
        let bits: Vec<u8> = pm.pixels().chunks_exact(8).map(|p| p.iter().fold(0, |b, p| b << 1 | (p.alpha() > 127) as u8)).collect();
        std::fs::write(out.join(format!("{name}.bits")), &bits).unwrap();
        code += &format!("pub static {}: [u8; {}] = *include_bytes!(\"{name}.bits\");\n", name.to_uppercase(), bits.len());
    }
    std::fs::write(out.join("icons.rs"), code).unwrap();
}
