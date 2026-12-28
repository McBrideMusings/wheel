//! A test binary of its own, not part of `it`: it builds `wheeld`, which on macOS rewrites the
//! binary other tests start, and cargo runs one test binary at a time.

include!("../source_hash.rs");

#[test]
fn only_files_wheeld_is_built_from_change_its_source_hash() {
    let repo = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = repo.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let unbuilt = [
        "daemon/src/bin/wheel-fake-agent.rs",
        "daemon/src/bin/wheel-fake-agent/pi.rs",
        "daemon/src/test_support.rs",
    ];
    let (trees, files) = inputs(repo.path());
    for name in files.iter().map(String::as_str).chain(unbuilt) {
        write(name, "one");
    }
    for tree in &trees {
        write(&format!("{tree}/lib.rs"), "one");
    }
    write("daemon/src/server.rs", "one");
    let hash = || source_hash(repo.path(), Vec::new());
    let before = hash();

    for name in unbuilt {
        write(name, "two");
        assert_eq!(hash(), before, "{name}");
    }
    write("daemon/src/server.rs", "two");
    assert_ne!(hash(), before);
}

/// Builds `wheeld` and returns it, with a current dep-info file beside it: `cargo test` writes
/// none, and one left by an earlier `cargo build` describes older source.
fn build_wheeld(repo: &Path) -> PathBuf {
    let tested = Path::new(env!("CARGO_BIN_EXE_wheeld"));
    let dir = tested.parent().unwrap();
    let profile = match dir.file_name().unwrap().to_str().unwrap() {
        "debug" => "dev",
        other => other,
    };
    // Naming a test target keeps the dev-dependencies' features, so what `cargo test` built is
    // reused.
    let mut cargo = std::process::Command::new(env!("CARGO"));
    // What cargo sets to describe this test's package: build scripts that watch these (ring's)
    // would rebuild here, and again in the next `cargo test`.
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        let described = [
            "CARGO_MANIFEST_",
            "CARGO_PKG_",
            "CARGO_CRATE_",
            "CARGO_BIN_",
        ];
        if described.iter().any(|prefix| text.starts_with(prefix)) || text == "OUT_DIR" {
            cargo.env_remove(name);
        }
    }
    let out = cargo
        .current_dir(repo)
        .args([
            "build",
            "-p",
            "wheeld",
            "--bin",
            "wheeld",
            "--test",
            "source_hash",
        ])
        .args(["--profile", profile, "--message-format=json"])
        .arg("--target-dir")
        .arg(dir.parent().unwrap())
        .stderr(std::process::Stdio::inherit())
        .output()
        .unwrap();
    assert!(out.status.success(), "cargo build -p wheeld failed");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|message| message["target"]["name"] == "wheeld" && message["executable"].is_string())
        .map(|message| PathBuf::from(message["executable"].as_str().unwrap()))
        .expect("cargo built no wheeld")
}

/// Cargo's dep-info beside the built `wheeld` names every local file it was compiled from, so a
/// new path crate or included file that the hash does not cover fails here.
#[test]
fn the_source_hash_covers_every_file_wheeld_is_built_from() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap();
    let covered: std::collections::HashSet<PathBuf> = sources(&repo)
        .into_iter()
        .map(|(_, path)| path.canonicalize().unwrap())
        .collect();
    let binary = build_wheeld(&repo);
    let dep_info = std::fs::read_to_string(binary.with_extension("d")).unwrap();
    let (_, read) = dep_info.trim().split_once(": ").unwrap();
    // A space inside a path is written `\ `.
    let read: Vec<PathBuf> = read
        .replace("\\ ", "\0")
        .split(' ')
        .map(|path| PathBuf::from(path.replace('\0', " ")))
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    assert!(read.contains(&repo.join("daemon/src/main.rs")));

    let target = binary.ancestors().nth(2).unwrap().canonicalize().unwrap();
    let mut missing = std::collections::BTreeSet::new();
    for file in read {
        // Folders are what `build.rs` watches, `artifacts/` is hashed as built-ins, and the
        // target folder holds what the build itself wrote.
        if !file.is_file()
            || !file.starts_with(&repo)
            || file.starts_with(&target)
            || file.starts_with(repo.join("artifacts"))
        {
            continue;
        }
        if !covered.contains(&file) {
            missing.insert(file.clone());
        }
        if file.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let manifest = file
            .ancestors()
            .skip(1)
            .map(|dir| dir.join("Cargo.toml"))
            .find(|manifest| manifest.is_file())
            .unwrap();
        if !covered.contains(&manifest) {
            missing.insert(manifest);
        }
    }
    assert!(
        missing.is_empty(),
        "built into wheeld and left out of daemon/source_hash.rs: {missing:#?}"
    );
}
