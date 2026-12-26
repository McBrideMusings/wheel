# The GPUI client, its own workspace. The root `make deploy-client` and `make deploy-dev` install it
# as /Applications/Wheel.app and /Applications/Wheel Dev.app (ADR-0040).
.PHONY: build build-dev build-check fixture-binaries test test-ui check run compare glass-ios ios-sim ios-device linux-shots help

help:
	@echo "build       build the binaries and target/app/Wheel.app"
	@echo "build-dev   the same as target/app/Wheel Dev.app (DEV icon, .dev id, its own wheeld on 7422)"
	@echo "build-check build, then target/app/check/Wheel.app: the bundle plus the hidden check"
	@echo "test        unit tests of the GPUI-free logic (wheel-gpui-core), no GPUI build"
	@echo "test-ui     unit tests of the code that draws (wheel-gpui and wheel-plugin-view, builds GPUI)"
	@echo "fixture-binaries  build the programs the fixture wheeld runs"
	@echo "check       hidden regression check against a fixture wheeld (no window shown)"
	@echo "run         show the client against a fixture wheeld"
	@echo "ios-sim     build the GPUI iPhone app (ios/) for the simulator SIM and install it (Mac only); IOS_ENV launches it"
	@echo "ios-device  build the GPUI iPhone app for the phone DEVICE, sign it with IOS_DEVELOPMENT_TEAM and install it (Mac only)"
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
	cargo +stable test --manifest-path Cargo.toml --lib -p wheel-gpui -p wheel-plugin-view -p wheel-views
	cargo +stable test --manifest-path Cargo.toml --lib --test layout -p wheel-plugin-view --features shot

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

# The GPUI iPhone app: wheel-ios (ios/) as a static library, linked by the UIKit host in ios/host.
# The simulator build is signed ad hoc: an unsigned app has no application identifier, and the Keychain refuses it (-34018).
# IOS_ENV, when set, launches it with those variables (`IOS_ENV="WHEEL_IOS_SCREEN=text_input"`).
SIM ?= booted
IOS_TARGET ?= aarch64-apple-ios-sim
IOS_APP = target/ios/build/Build/Products/Debug-iphonesimulator/WheelGPUI.app
ios-sim:
	IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo +stable build --manifest-path Cargo.toml -p wheel-ios --target $(IOS_TARGET)
	xcodegen generate --spec ios/host/project.yml
	xcodebuild -quiet -project ios/host/WheelGPUI.xcodeproj -scheme WheelGPUI -sdk iphonesimulator -configuration Debug \
		-derivedDataPath target/ios/build WHEEL_IOS_LIB_DIR=$(CURDIR)/target/$(IOS_TARGET)/debug ARCHS=arm64 \
		CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual build
	xcrun simctl install $(SIM) $(IOS_APP)
ifneq ($(IOS_ENV),)
	env $(foreach kv,$(IOS_ENV),SIMCTL_CHILD_$(kv)) xcrun simctl launch --terminate-running-process $(SIM) com.piercemakes.wheel.gpui
endif

# The same app for a real iPhone DEVICE (its UDID), signed by team IOS_DEVELOPMENT_TEAM (both read
# from ~/.claude/.env when unset) and installed on it; IOS_ENV launches it with those variables.
ios-device:
	bash tools/ios-device.sh $(IOS_ENV)

# The vendored GPUI iOS fork's own demos (vendor/gpui-glass), built for the simulator and launched there.
DEMO ?= text_input
glass-ios:
	git submodule update --init vendor/gpui-glass
	cd vendor/gpui-glass && cargo gpui run ios $(DEMO) --sim
