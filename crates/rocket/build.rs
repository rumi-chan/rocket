use resvg::{tiny_skia, usvg};
use std::{fs, path::PathBuf};

fn render(name: &str, w: u32, h: u32) -> Vec<u8> {
    let svg = fs::read(format!("assets/{name}.svg")).unwrap();
    let tree = usvg::Tree::from_data(&svg, &Default::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    let scale = w as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // Both ICO and cpui expect straight alpha.
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn build_icons() -> PathBuf {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for (name, w, h) in [
        ("rocket-lockup-tagline-dark", 862, 232),
        ("rocket-app-icon", 128, 128),
        ("rocket-tray-light", 32, 32),
        ("rocket-tray-dark", 32, 32),
    ] {
        fs::write(out.join(format!("{name}.rgba")), render(name, w, h)).unwrap();
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let rgba = render("rocket-app-icon", 1024, 1024);
        ico::IconImage::from_rgba_data(1024, 1024, rgba)
            .write_png(fs::File::create(out.join("Rocket-1024.png")).unwrap())
            .unwrap();
    }
    let mut icons = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
        let name = if size < 28 {
            "rocket-windows-micro"
        } else {
            "rocket-app-icon-windows"
        };
        let rgba = render(name, size, size);
        if matches!(size, 16 | 128) {
            fs::write(out.join(format!("rocket-{size}.rgba")), &rgba).unwrap();
        }
        let image = ico::IconImage::from_rgba_data(size, size, rgba);
        if size == 128 {
            image
                .write_png(fs::File::create(out.join("rocket.png")).unwrap())
                .unwrap();
        }
        icons.add_entry(ico::IconDirEntry::encode(&image).unwrap());
    }
    let path = out.join("rocket.ico");
    icons.write(fs::File::create(&path).unwrap()).unwrap();
    path
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    let icon = build_icons();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        tauri_winres::WindowsResource::new()
            .set_icon(icon.to_str().unwrap())
            .set("ProductName", "Rocket")
            .set(
                "FileDescription",
                "Rocket · Unofficial Locket client for Windows",
            )
            .set("OriginalFilename", "rocket.exe")
            .compile()
            .expect("embed Rocket icon and version information");
    }
    println!("cargo:rerun-if-changed=widget.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Windows requires a compatibility manifest for layered child windows.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTINPUT:{}/widget.manifest",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
