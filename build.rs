use std::{env, fs, path::PathBuf};

fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let logo = image::load_from_memory(include_bytes!("ui/icons/logo.png")).unwrap();
    let mut icons = ico::IconDir::new(ico::ResourceType::Icon);
    for size in [16, 24, 32, 48, 64, 128, 256] {
        let pixels = logo.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        let image = ico::IconImage::from_rgba_data(size, size, pixels.into_rgba8().into_raw());
        icons.add_entry(ico::IconDirEntry::encode(&image).unwrap());
    }
    let path = out.join("toolbox.ico");
    icons.write(fs::File::create(&path).unwrap()).unwrap();
    let rc = out.join("toolbox.rc");
    let version = env!("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    fs::write(
        &rc,
        format!(
            r#"1 ICON "{}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileDescription", "Toolbox\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "OriginalFilename", "Toolbox.exe\0"
            VALUE "ProductName", "Toolbox\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
            path.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
