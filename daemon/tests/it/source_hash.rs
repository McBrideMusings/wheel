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
    for name in FILES.iter().copied().chain(unbuilt) {
        write(name, "one");
    }
    for tree in TREES {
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
