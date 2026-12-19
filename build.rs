use std::{env, fs, path::PathBuf};

fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let tree =
        resvg::usvg::Tree::from_data(include_bytes!("ui/icons/logo.svg"), &Default::default())
            .unwrap();
    let mut icons = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 24, 32, 48, 64, 128, 256] {
        let mut pixels = resvg::tiny_skia::Pixmap::new(size, size).unwrap();
        let scale = size as f32 / tree.size().width();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixels.as_mut(),
        );
        let png = pixels.encode_png().unwrap();
        let image = ico::IconImage::read_png(std::io::Cursor::new(png)).unwrap();
        icons.add_entry(ico::IconDirEntry::encode(&image).unwrap());
    }
    let path = out.join("toolbox.ico");
    icons.write(fs::File::create(&path).unwrap()).unwrap();
    let rc = out.join("toolbox.rc");
    fs::write(
        &rc,
        format!(
            "1 ICON \"{}\"",
            path.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
