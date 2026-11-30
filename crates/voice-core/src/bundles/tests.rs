use super::*;

fn manifest() -> Manifest {
    serde_json::from_str(include_str!(
        "../../../../docs/examples/parakeet.voicepack/manifest.json"
    ))
    .unwrap()
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let parent = if Path::new("/tmp/opencode").is_dir() {
            PathBuf::from("/tmp/opencode")
        } else {
            std::env::temp_dir()
        };
        let path = parent.join(format!(
            "arxell-bundle-{}-{}",
            std::process::id(),
            getrandom::u64().unwrap()
        ));
        fs::create_dir(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        path
    }
    fn manifest(&self, manifest: &Manifest) {
        self.write(MANIFEST_NAME, &serde_json::to_vec(manifest).unwrap());
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn checked_in_example_matches_the_existing_pinned_model() {
    let manifest = manifest();
    manifest.validate().unwrap();
    assert_eq!(manifest.id, DEFAULT_MODEL_ID);
    assert_eq!(manifest.files[0].sha256, DEFAULT_MODEL_SHA256);
    assert_eq!(manifest.files[0].bytes, DEFAULT_MODEL_SIZE);
}

#[test]
fn unsupported_versions_identity_and_pipeline_fail_before_weights_are_opened() {
    let root = Fixture::new();
    for key in ["schema_version", "id", "pipeline"] {
        let mut value = serde_json::to_value(manifest()).unwrap();
        value[key] = if key == "schema_version" {
            serde_json::json!(2)
        } else {
            serde_json::json!("unsupported")
        };
        root.write(MANIFEST_NAME, &serde_json::to_vec(&value).unwrap());
        assert!(
            VerifiedBundle::open(&root.0)
                .unwrap_err()
                .contains("unsupported")
        );
    }
}

#[test]
fn audio_language_and_capability_mismatches_are_refused() {
    let mut changed = manifest();
    changed.audio.sample_rate_hz = 44100;
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.audio.channels = 2;
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.languages.push("de".into());
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.capabilities.batch = false;
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.capabilities.streaming = false;
    assert!(changed.validate().is_err());
}

#[test]
fn a_manifest_cannot_self_approve_new_model_bytes() {
    let mut changed = manifest();
    changed.files[0].sha256 = "0".repeat(64);
    assert!(changed.validate().unwrap_err().contains("curated"));
    let mut changed = manifest();
    changed.files[0].bytes -= 1;
    assert!(changed.validate().unwrap_err().contains("curated"));
    let mut changed = manifest();
    changed.files.clear();
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.files.push(changed.files[0].clone());
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.files[0].role = "executable".into();
    assert!(changed.validate().is_err());
    let mut changed = manifest();
    changed.files[0].sha256.make_ascii_uppercase();
    changed.validate().unwrap();
}

#[test]
fn portable_paths_refuse_traversal_aliases_devices_and_ads() {
    for path in [
        "",
        "../model.gguf",
        "/model.gguf",
        "a/../../model.gguf",
        "a/./model.gguf",
        "a//model.gguf",
        "a/",
        "C:/model.gguf",
        "C:\\model.gguf",
        "\\\\server\\model.gguf",
        "model.gguf:stream",
        "model\0.gguf",
        "model\n.gguf",
        "CON",
        " CON.gguf",
        "COM0",
        "con.gguf",
        "COM1.gguf",
        "COM¹.gguf",
        "LPT9",
        "LPT1 .gguf",
        "aux",
        "weights./model.gguf",
        "weights /model.gguf",
        "model.gguf ",
        "model.gguf.",
        "model?.gguf",
        "model*.gguf",
        "model|x.gguf",
    ] {
        assert!(validate_relative_path(path).is_err(), "{path:?}");
    }
    assert!(validate_relative_path(&"x".repeat(129)).is_err());
    assert!(validate_relative_path(&"a/".repeat(257)).is_err());
    for path in [
        "model.gguf",
        "weights/model.gguf",
        "模型/model.gguf",
        "com10.gguf",
        ".weights/model.gguf",
    ] {
        validate_relative_path(path).unwrap();
    }
}

#[test]
fn duplicate_unknown_missing_and_malformed_metadata_is_not_ignored() {
    let root = Fixture::new();
    let source = serde_json::to_string(&manifest()).unwrap();
    for invalid in [
        source.replacen('{', "{\"schema_version\":1,", 1),
        source.replacen('{', "{\"post_install\":\"must-not-run\",", 1),
        source.replace("\"channels\":1", "\"channels\":1,\"arbitrary\":true"),
        source.replace("\"schema_version\":1,", ""),
        source[..source.len() / 2].to_string(),
    ] {
        root.write(MANIFEST_NAME, invalid.as_bytes());
        assert!(
            VerifiedBundle::open(&root.0)
                .unwrap_err()
                .contains("manifest")
        );
    }
}

#[test]
fn manifest_size_is_bounded_before_parsing() {
    let root = Fixture::new();
    root.write(MANIFEST_NAME, &vec![b' '; MAX_MANIFEST_BYTES as usize + 1]);
    assert!(
        VerifiedBundle::open(&root.0)
            .unwrap_err()
            .contains("64 KiB")
    );
}

#[test]
fn truncated_or_missing_real_model_is_refused() {
    let root = Fixture::new();
    root.manifest(&manifest());
    assert!(VerifiedBundle::open(&root.0).is_err());
    root.write("model.gguf", b"not the curated model");
    assert!(
        VerifiedBundle::open(&root.0)
            .unwrap_err()
            .contains("size mismatch")
    );
}

fn abc_artifact() -> Artifact {
    Artifact {
        role: "model".into(),
        path: "data".into(),
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
    }
}

#[test]
fn artifact_hashing_is_streamed_and_not_a_size_or_mtime_cache() {
    let root = Fixture::new();
    let path = root.write("data", b"abc");
    let artifact = abc_artifact();
    verify_artifact(&path, &artifact).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    root.write("data", b"abd");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    file.set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert!(
        verify_artifact(&path, &artifact)
            .unwrap_err()
            .contains("SHA-256")
    );
    root.write("data", b"abcd");
    assert!(
        verify_artifact(&path, &artifact)
            .unwrap_err()
            .contains("size mismatch")
    );
}

#[test]
fn directories_cannot_be_loaded_as_artifacts_or_manifests() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("model.gguf")).unwrap();
    assert!(contained_path(&root.0, "model.gguf").is_err());
    fs::create_dir(root.0.join(MANIFEST_NAME)).unwrap();
    assert!(VerifiedBundle::open(&root.0).is_err());
}

#[test]
fn nested_regular_file_resolution_stays_under_the_root() {
    let root = Fixture::new();
    fs::create_dir(root.0.join("weights")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.0.join("weights"), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = root.write("weights/model.gguf", b"abc");
    let canonical = fs::canonicalize(&root.0).unwrap();
    assert_eq!(
        contained_path(&canonical, "weights/model.gguf").unwrap(),
        fs::canonicalize(path).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn symlink_roots_manifests_files_and_directories_are_refused() {
    use std::os::unix::fs::symlink;
    let root = Fixture::new();
    let outside = Fixture::new();
    outside.manifest(&manifest());
    outside.write("model.gguf", b"abc");
    symlink(&outside.0, root.0.join("alias")).unwrap();
    assert!(
        VerifiedBundle::open(&PathBuf::from(format!(
            "{}/",
            root.0.join("alias").display()
        )))
        .unwrap_err()
        .contains("symlink")
    );
    assert!(
        VerifiedBundle::open(&root.0.join("alias/."))
            .unwrap_err()
            .contains("symlink")
    );
    assert!(
        VerifiedBundle::open(&root.0.join("alias"))
            .unwrap_err()
            .contains("symlink")
    );
    symlink(outside.0.join(MANIFEST_NAME), root.0.join(MANIFEST_NAME)).unwrap();
    assert!(
        VerifiedBundle::open(&root.0)
            .unwrap_err()
            .contains("symlink")
    );
    symlink(outside.0.join("model.gguf"), root.0.join("model.gguf")).unwrap();
    assert!(
        contained_path(&root.0, "model.gguf")
            .unwrap_err()
            .contains("symlink")
    );
    assert!(
        contained_path(&root.0, "alias/model.gguf")
            .unwrap_err()
            .contains("symlink")
    );
}

#[cfg(unix)]
#[test]
fn writable_by_other_users_and_nonregular_members_are_refused() {
    use std::os::unix::fs::PermissionsExt;
    let root = Fixture::new();
    root.manifest(&manifest());
    fs::set_permissions(
        root.0.join(MANIFEST_NAME),
        fs::Permissions::from_mode(0o666),
    )
    .unwrap();
    assert!(
        VerifiedBundle::open(&root.0)
            .unwrap_err()
            .contains("writable")
    );
    fs::set_permissions(
        root.0.join(MANIFEST_NAME),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(
        VerifiedBundle::open(&root.0)
            .unwrap_err()
            .contains("writable")
    );
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(root.0.join("socket")).unwrap();
    assert!(
        contained_path(&root.0, "socket")
            .unwrap_err()
            .contains("regular")
    );
}
