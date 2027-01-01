fn main() {
    println!("cargo:rerun-if-changed=ui/app.slint");
    println!("cargo:rerun-if-changed=ui/windows-menu.slint");
    println!("cargo:rerun-if-changed=ui/icons");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        compile_with_stack("ui/app.slint".into());
        return;
    }

    // Slint's winit backend uses the system menu on Windows, which does not
    // follow the application's dark palette. Keep the native menu elsewhere.
    let source = std::fs::read_to_string("ui/app.slint").unwrap();
    let (before, remainder) = source.split_once("    // NATIVE_MENU_BEGIN").unwrap();
    let (_, after) = remainder.split_once("    // NATIVE_MENU_END").unwrap();
    let windows_menu = std::fs::read_to_string("ui/windows-menu.slint").unwrap();
    let source = format!("{before}{after}")
        .replace("        // WINDOWS_MENU_INSERT", &windows_menu)
        .replace(
            "in property <length> intro-header-y: 13px;",
            "in property <length> intro-header-y: 49px;",
        );
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let icons = output.join("icons");
    std::fs::create_dir_all(&icons).unwrap();
    for entry in std::fs::read_dir("ui/icons").unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), icons.join(entry.file_name())).unwrap();
    }
    let generated = output.join("app.slint");
    std::fs::write(&generated, source).unwrap();
    compile_with_stack(generated);
}

fn compile_with_stack(source: std::path::PathBuf) {
    std::thread::Builder::new()
        .name("slint-compiler".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let config = slint_build::CompilerConfiguration::new()
                .with_style("fluent".into())
                .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
            slint_build::compile_with_config(source, config).unwrap()
        })
        .unwrap()
        .join()
        .unwrap();
}
