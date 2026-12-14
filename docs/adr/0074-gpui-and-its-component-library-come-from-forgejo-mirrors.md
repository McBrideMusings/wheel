# ADR-0074: GPUI and its component library come from Forgejo mirrors

The Mac client is GPUI (ADR-0040), and Wheel changes GPUI's macOS platform crate and gpui-component. Each lives in a mirror of its upstream on the project's Forgejo, with one branch named `wheel` that holds Wheel's changes as commits on top of the upstream commit Wheel builds from:

- `zed`: Zed's `gpui-embedded-in-gpui` branch, with `gpui_macos`'s changes. The client takes `gpui`, `gpui_platform` and `gpui_macos` from it.
- `gpui-component`: tag v0.5.1, with the `ui` crate's source changed to compile against that `gpui`. Its workspace takes `gpui` and `gpui-macros` from the `zed` mirror's `wheel` branch, so cargo links one `gpui`.
- `gpui-glass`: Glass-HQ's GPUI fork, whose iOS platform crates the iPhone port builds on. It is a git submodule at `clients/gpui/vendor/gpui-glass`, so its demos build from this checkout (`make -C clients/gpui glass-ios`).

`clients/gpui/Cargo.toml` names the first two as git dependencies on branch `wheel`, and `Cargo.lock` pins the commit. A change to one of them is a commit on that mirror's `wheel` branch, pushed to Forgejo, then `cargo update -p <crate>` in `clients/gpui`. A change offered upstream goes from a branch of the person's own fork of that upstream, cut from the mirror's commit.

Committed URLs name the SSH host alias `forgejo` (`ssh://git@forgejo/pierce/<repo>.git`), never the Forgejo host itself: each machine that builds the client maps the alias in `~/.ssh/config`. Only git's own ssh reads that file, so `.cargo/config.toml` sets `net.git-fetch-with-cli`.

A copy of a crate inside this repo would hold the same changes with no history of what changed against upstream and no way to rebase onto a newer upstream or offer a change back.
