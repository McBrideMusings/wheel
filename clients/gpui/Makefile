# The GPUI client, its own workspace. The root `make deploy-client` and `make deploy-dev` install it
# as /Applications/Wheel.app and /Applications/Wheel Dev.app (ADR-0040).
.PHONY: build build-dev build-check fixture-binaries test test-ui check run compare glass-ios linux-shots help

help:
	@echo "build       build the binaries and target/app/Wheel.app"
	@echo "build-dev   the same as target/app/Wheel Dev.app (DEV icon, .dev id, its own wheeld on 7422)"
	@echo "build-check build, then target/app/check/Wheel.app: the bundle plus the hidden check"
	@echo "test        unit tests of the GPUI-free logic (wheel-gpui-core), no GPUI build"
	@echo "test-ui     unit tests of the code that draws (wheel-gpui and wheel-plugin-view, builds GPUI)"
	@echo "fixture-binaries  build the programs the fixture wheeld runs"
	@echo "check       hidden regression check against a fixture wheeld (no window shown)"
	@echo "run         show the client against a fixture wheeld"
	@echo "glass-ios   build the vendored GPUI iOS demo DEMO (default text_input) and launch it in the booted simulator (Mac only)"
	@echo "compare     the client hidden on one fixture wheeld: startup, memory, CPU, frames (results in /private/tmp/claude/wheel/compare)"
	@echo "linux-shots the gallery plugin's page drawn headless to PNGs in SHOTS (default /tmp/wheel-shots; Linux, needs a Vulkan or GL driver)"

build:
	python3 tools/build.py release

build-dev:
	python3 tools/build.py dev

build-check:
	python3 tools/build.py release --check

test:
	cargo +stable test --manifest-path Cargo.toml -p wheel-gpui-core -p wheel-luau

test-ui:
	cargo +stable test --manifest-path Cargo.toml --lib -p wheel-gpui -p wheel-plugin-view

# The gallery's page drawn with no window by wheel-plugin-view's shot harness: from its script, and again
# from the tree the script returned.
SHOTS ?= /tmp/wheel-shots
SHOT_SIZE ?= 1000x1400
SHOT = cargo +stable run --manifest-path Cargo.toml -p wheel-plugin-view --features shot --example shot --
linux-shots:
	mkdir -p $(SHOTS)
	$(SHOT) ../../plugins/gallery/panes/gallery.luau $(SHOT_SIZE) $(SHOTS)/gallery.png --tree $(SHOTS)/gallery.json
	$(SHOT) $(SHOTS)/gallery.json $(SHOT_SIZE) $(SHOTS)/gallery-tree.png

# The programs the fixture wheeld runs, built from the repo root so a stale build never fails the check.
fixture-binaries:
	python3 tools/fixture.py

check: build-check fixture-binaries
	python3 tools/check.py

run: build fixture-binaries
	python3 tools/run.py

compare: build
	python3 tools/compare.py

# The vendored GPUI iOS fork's own demos (vendor/gpui-glass), built for the simulator and launched there.
DEMO ?= text_input
glass-ios:
	git submodule update --init vendor/gpui-glass
	cd vendor/gpui-glass && cargo gpui run ios $(DEMO) --sim
