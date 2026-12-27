use std::path::PathBuf;

#[test]
fn all_bundled_hshaders_validate_with_naga_and_zero_missing_wgsl() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let shader_dir = manifest_dir
        .join("../../.local/android/gradle-assets/shaderpacks");
    assert!(
        shader_dir.is_dir(),
        "Expected bundled shaderpacks directory at {}",
        shader_dir.display()
    );

    let mut hshaders: Vec<PathBuf> = std::fs::read_dir(&shader_dir)
        .expect("read_dir shaderpacks")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("hshader"))
        .collect();
    hshaders.sort();

    assert!(
        !hshaders.is_empty(),
        "Expected at least 1 bundled .hshader pack (freedom_native.hshader), found 0"
    );

    let mut found_flagship = false;
    let mut passed = 0usize;
    let mut failures = Vec::new();
    for path in &hshaders {
        let fname = path.file_name().unwrap().to_string_lossy().to_string();
        if fname == "freedom_native.hshader" {
            found_flagship = true;
        }
        match horizon_shader_api::Pack::read(path) {
            Err(err) => failures.push(format!("{fname}: Pack::read failed: {err}")),
            Ok(pack) => match horizon_shader_api::check(&pack) {
                Ok(report) => {
                    println!(
                        "PASS {:30} id={:<22} files={} stages={} api={}",
                        fname,
                        pack.manifest.id,
                        pack.files.len(),
                        report.stages.len(),
                        pack.manifest.api,
                    );
                    passed += 1;
                }
                Err(problems) => {
                    let msg = problems
                        .iter()
                        .map(|p| p.to_string())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    failures.push(format!("{fname}: FAILED: {msg}"));
                }
            },
        }
    }

    assert!(
        found_flagship,
        "Expected freedom_native.hshader in {}",
        shader_dir.display()
    );
    assert!(
        failures.is_empty(),
        "Bundled shader validation failed ({} passed, {} failed):\n{}",
        passed,
        failures.len(),
        failures.join("\n")
    );
    println!("=== ALL {passed} BUNDLED .hshader PACKS PASSED: 0 MISSING WGSL, 100% NAGA + SPIR-V/MSL/DX12 OK ===");
}
