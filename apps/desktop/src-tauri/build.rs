fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    // Without this the embedded frontend bytes are frozen at whatever dist
    // existed the last time an icon or the config changed. Once any
    // rerun-if-changed is emitted cargo tracks ONLY the listed paths, so a
    // rebuilt frontend silently left the asset map pointing at chunks whose
    // bytes were never written to OUT_DIR. Requests for those chunks 404,
    // Tauri's SPA fallback answers with index.html, the browser rejects it as
    // text/html, and the app hangs on the splash with an empty #root.
    println!("cargo:rerun-if-changed=../dist");
    println!("cargo:rerun-if-changed=haru.rc");
    println!("cargo:rerun-if-changed=haru.manifest");

    // A Rust test harness imports TaskDialogIndirect from comctl32.dll but the
    // toolchain's default manifest does not request Common Controls v6, so the
    // process dies with STATUS_ENTRYPOINT_NOT_FOUND. tauri-build's manifest is
    // linked to binaries only (rustc-link-arg-bins), which is why tests were
    // broken even though the app was not. Link one manifest to every
    // binary-like target instead, and let tauri-build skip its own so the
    // executable has exactly one RT_MANIFEST. Non-Windows targets are a no-op.
    let resource = embed_resource::compile_for_everything("haru.rc", embed_resource::NONE);
    let own_manifest = matches!(
        resource,
        embed_resource::CompilationResult::Ok | embed_resource::CompilationResult::NotWindows
    );
    if let Err(err) = resource.manifest_optional() {
        println!("cargo:warning=haru.rc was not embedded: {err}");
    }

    #[allow(unused_mut)]
    let mut attributes = tauri_build::Attributes::new();
    #[cfg(windows)]
    if own_manifest {
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    }

    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
