include!("../../source_hash.rs");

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
    let binary = Path::new(env!("CARGO_BIN_EXE_wheeld"));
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
