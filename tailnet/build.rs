//! Builds libtailscale (tsnet behind a C API) as a static archive with Go, and links it.
//!
//! The source is one pinned commit of github.com/tailscale/libtailscale, fetched through Go's module
//! cache and refused unless its checksum is `SUM`. Go's own build cache makes the compile happen
//! once per machine and version. A cross build takes its C compiler from `CC_<target>` (what
//! `cargo zigbuild` sets) and archives with `zig ar`: the Mac's `ar` cannot index Linux objects.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

const MODULE: &str = "github.com/tailscale/libtailscale@v0.0.0-20261203213658-da5e102031f1";
const SUM: &str = "h1:aTsnYqdU2jkxL+WR2pgQzwEB75HD44XFLN9l8iODhMQ=";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/wheel_exec_darwin.go");
    println!("cargo:rerun-if-env-changed=WHEEL_GO");
    let go = std::env::var("WHEEL_GO").unwrap_or_else(|_| "go".into());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let target = std::env::var("TARGET").unwrap();
    let source = quiet_copy(&download(&go, &out), &out.join("src"));

    let mut build = Command::new(&go);
    build
        .current_dir(&source)
        .env("CGO_ENABLED", "1")
        .env("GOFLAGS", "-mod=readonly")
        .env("GOOS", goos(&target))
        .env("GOARCH", goarch(&target));
    let mut ldflags = String::from("-s -w");
    if target != std::env::var("HOST").unwrap() {
        let name = format!("CC_{}", target.replace('-', "_"));
        println!("cargo:rerun-if-env-changed={name}");
        let cc = std::env::var(&name).unwrap_or_else(|_| panic!("a cross build of wheel-tailnet needs {name}; use cargo zigbuild"));
        let zig = std::env::var("ZIG").expect("ZIG names tools/zig (.cargo/config.toml)");
        let ar = out.join("zig-ar");
        std::fs::write(&ar, format!("#!/bin/sh\nexec '{zig}' ar \"$@\"\n")).unwrap();
        std::fs::set_permissions(&ar, std::fs::Permissions::from_mode(0o755)).unwrap();
        build.env("CC", cc);
        ldflags.push_str(&format!(" '-extar={}'", ar.display()));
    }
    let archive = out.join("libtailscale.a");
    build
        .args(["build", "-trimpath", "-buildmode=c-archive"])
        .arg(format!("-ldflags={ldflags}"))
        .arg("-o")
        .arg(&archive)
        .arg(".");
    run(&mut build);

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=tailscale");
    if target.contains("apple") {
        for framework in ["CoreFoundation", "Security", "IOKit"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        println!("cargo:rustc-link-lib=resolv");
    }
}

/// The module's source directory in Go's module cache, downloaded when it is not there.
fn download(go: &str, out: &Path) -> PathBuf {
    let report = run(Command::new(go).current_dir(out).args(["mod", "download", "-json", MODULE]));
    let field = |name: &str| {
        let prefix = format!("\"{name}\": \"");
        report
            .lines()
            .find_map(|l| l.trim().strip_prefix(&prefix)?.split('"').next())
            .unwrap_or_else(|| panic!("`go mod download` reported no {name}: {report}"))
            .to_owned()
    };
    let sum = field("Sum");
    assert_eq!(sum, SUM, "{MODULE} is not the source this build pins");
    PathBuf::from(field("Dir"))
}

/// A copy of the source with Go's default logger silenced: tsnet prints the login link through it
/// to stderr, which on Linux is the journal, and libtailscale offers no way to redirect it.
fn quiet_copy(from: &Path, to: &Path) -> PathBuf {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_file() && (name.ends_with(".go") && !name.ends_with("_test.go") || name.starts_with("go.") || name.ends_with(".h") || name.ends_with(".c")) {
            std::fs::write(to.join(&name), std::fs::read(entry.path()).unwrap()).unwrap();
        }
    }
    std::fs::write(to.join("wheel_quiet.go"), "package main\n\nimport (\n\t\"io\"\n\t\"log\"\n)\n\nfunc init() { log.SetOutput(io.Discard) }\n").unwrap();
    // Wheel's own export, built into the same Go runtime (a macOS build only, by its name).
    std::fs::write(to.join("wheel_exec_darwin.go"), include_str!("src/wheel_exec_darwin.go")).unwrap();
    to.to_path_buf()
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap_or_else(|e| panic!("cannot run {command:?}: {e}"));
    assert!(
        output.status.success(),
        "{command:?} failed ({}):\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn goos(target: &str) -> &'static str {
    if target.contains("apple-darwin") {
        "darwin"
    } else if target.contains("linux") {
        "linux"
    } else {
        panic!("wheeld does not build for {target}")
    }
}

fn goarch(target: &str) -> &'static str {
    match target.split('-').next() {
        Some("aarch64") => "arm64",
        Some("x86_64") => "amd64",
        _ => panic!("wheeld does not build for {target}"),
    }
}
