//! Compiles the window. Fonts and pictures go into the program, so that it is one file.

fn main() -> Result<(), slint_build::CompileError> {
    // Which of the launchers in an update manifest is this one.
    let target = std::env::var("TARGET").expect("set by Cargo");
    println!("cargo:rustc-env=SIXM_TARGET={target}");
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app.slint", config)
}
