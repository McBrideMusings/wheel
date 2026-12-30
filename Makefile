# Wheel's tasks. Run from anywhere with `make -C <repo> <target>`; Wheel's runner buttons
# ([runner] in wheel.toml) call these. A client deploy never restarts the server (ADR-0020):
# deploy-client replaces the app and leaves wheeld running, restart-server is its own step.

ROOT := $(patsubst %/,%,$(dir $(abspath $(lastword $(MAKEFILE_LIST)))))
PROJECT_TOOLS := $(ROOT)/.claude/skills/project-verify/tools

.PHONY: help build-server dev test test-land test-mac test-rust-remote chat-lib test-rust test-fast test-wheelkit test-wheelui test-wheelluau test-scripts vet fmt kill \
	deploy-client deploy-dev restart-server restart-server-dev deploy-linux add-linux-host restart-server-linux deploy-linux-plugins deploy-phone deploy-phone-ota ios-check \
	grid-motion idle-chat lsregister-prune icon-render \
	snapshot-deploy-client snapshot-deploy-dev snapshot-deploy-linux

help: ## List the targets
	@awk -F':.*## ' '/^[a-z-]+:.*## / { printf "  %-20s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

build-server: ## Build wheeld and the wheel CLI (cargo, debug)
	cd $(ROOT) && cargo build

dev: ## Run wheeld from source on its default port
	cd $(ROOT) && cargo build --bin wheeld-tty && cargo run --bin wheeld

test: test-rust test-wheelkit test-wheelui test-wheelluau test-scripts ## Run every test suite

# Only HEAD is tested, so commit first. The two halves run on different machines, at the same time.
test-land: ## Every suite, as a landing runs it: the Rust tests on WHEEL_BUILD_HOST, the Swift and shell tests here
	$(MAKE) -j2 test-rust-remote test-mac

test-rust-remote: ## test-rust for HEAD on WHEEL_BUILD_HOST
	$(ROOT)/tools/test-rust-remote.sh

test-mac: ## The Swift and shell suites, one after another
	$(MAKE) -j1 test-wheelkit test-wheelui test-wheelluau test-scripts

test-rust: ## Every Rust test through cargo-nextest (tools/nextest), then the doctests
	cd $(ROOT) && tools/nextest run --no-run
	$(ROOT)/tools/prune-objects.py
	cd $(ROOT) && tools/nextest run
	cd $(ROOT) && cargo test --doc

test-fast: ## Rust unit tests only, no integration binaries (nextest's fast profile)
	cd $(ROOT) && tools/nextest run --profile fast

lint-wheelkit: ## SwiftLint over WheelKit: no force-unwrap, try!, as!, unchecked range or subscript (a trap ends the app)
	swiftlint lint --strict --config $(ROOT)/.swiftlint.yml --quiet $(ROOT)/apple/WheelKit/Sources

chat-lib: ## Build the shared chat library for the iPhone, simulator and Mac, with its Swift (apple/WheelChat/Generated)
	bash $(ROOT)/tools/build-chat-lib.sh

test-wheelkit: lint-wheelkit chat-lib ## swift test on WheelKit, after the lint
	swift test --package-path $(ROOT)/apple/WheelKit

test-wheelui: chat-lib ## swift test on WheelUI (builds WheelLuau's C++ and Textual)
	swift test --package-path $(ROOT)/apple/WheelUI

test-wheelluau: ## swift test on WheelLuau (the pane-script VM)
	swift test --package-path $(ROOT)/apple/WheelLuau

test-scripts: ## The shell tests that need no daemon or app
	bash $(ROOT)/artifacts/companion/sessions.test.sh
	bash $(ROOT)/tools/tests/snapshot-run.sh
	bash $(ROOT)/tools/tests/prune-objects.sh
	bash $(ROOT)/tools/tests/linux-hosts.sh
	bash $(ROOT)/tools/tests/test-rust-remote.sh
	bash $(ROOT)/tools/tests/linux-pages.sh
	[ "$$(uname -s)" != Linux ] || bash $(ROOT)/tools/tests/linux-plugins.sh
	node --test $(ROOT)/daemon/tests/page_app.test.mjs $(ROOT)/daemon/tests/page_stream.test.mjs
	bash $(ROOT)/tools/match-server-level.test.sh
	bash $(ROOT)/tools/detached.test.sh
	bash $(ROOT)/clients/gpui/server/wheel-server.test.sh
	bash $(ROOT)/tools/tests/wheel-server-rollback.sh
	bash $(ROOT)/tools/tests/wheel-server-prune.sh
	bash $(ROOT)/tools/tests/wheel-restart-prune.sh

vet: ## Clippy with warnings as errors, and the workspace-hack current (cargo install --locked cargo-hakari)
	cd $(ROOT) && cargo clippy --all-targets -- -D warnings
	cd $(ROOT) && cargo hakari generate --diff && cargo hakari manage-deps --dry-run

fmt: ## Format the Rust tree
	cd $(ROOT) && cargo fmt

kill: ## Stop a wheeld left running by `make dev`
	-pkill -f '$(ROOT)/target/debug/wheeld'

# A deploy runs detached (tools/detached.sh): its compat-level step re-executes wheeld, which ends
# the agent that started the deploy, and the host restarts and plugin installs still have to run.
# Each deploy builds a snapshot of this checkout taken when it starts (tools/snapshot-run.sh), so a
# commit landed mid-build never reaches the bundle; the snapshot runs the matching snapshot-* target.
deploy-client: ## Build the GPUI client and install it as /Applications/Wheel.app, then deploy-linux; the Mac's wheeld keeps running
	bash $(ROOT)/tools/detached.sh $(HOME)/Library/Logs/wheel/deploy-client.log bash $(ROOT)/tools/snapshot-run.sh release $(MAKE) snapshot-deploy-client

# The hosts are built and staged before the app is swapped and restarted right after it, so a
# deploy that raises the compat level leaves the new app facing an old host for seconds, not for
# the length of the Linux build (the app shows "incompatible" for that host's windows until then).
snapshot-deploy-client:
	bash $(ROOT)/tools/linux-server.sh deploy
	bash $(ROOT)/tools/install-app.sh release
	bash $(ROOT)/tools/linux-server.sh restart
	bash $(ROOT)/tools/linux-server.sh pages
	bash $(ROOT)/tools/linux-server.sh plugins

deploy-dev: ## Build the dev GPUI client (DEV icon, .dev id, its own wheeld) and install it as /Applications/Wheel Dev.app
	bash $(ROOT)/tools/detached.sh $(HOME)/Library/Logs/wheel/deploy-dev-run.log bash $(ROOT)/tools/snapshot-run.sh dev $(MAKE) snapshot-deploy-dev

snapshot-deploy-dev:
	bash $(ROOT)/tools/install-app.sh dev

restart-server: ## Restart Wheel.app's wheeld from its bundle, then restart-server-linux; a wheeld that re-executes in place keeps its terminals (ADR-0063)
	bash $(ROOT)/tools/restart-server.sh release

restart-server-dev: ## Restart Wheel Dev.app's wheeld from its bundle
	bash $(ROOT)/tools/restart-server.sh dev

deploy-linux: ## Build wheeld on WHEEL_BUILD_HOST, stage it on each Linux host (WHEEL_LINUX_HOSTS) and run it there (restart-server-linux), then deploy-linux-plugins
	bash $(ROOT)/tools/snapshot-run.sh release $(MAKE) snapshot-deploy-linux

snapshot-deploy-linux:
	bash $(ROOT)/tools/linux-server.sh deploy
	bash $(ROOT)/tools/linux-server.sh restart
	bash $(ROOT)/tools/linux-server.sh pages
	bash $(ROOT)/tools/linux-server.sh plugins

deploy-linux-plugins: ## Copy this checkout's plugins (kennel, statusline, swarmchat) to each Linux host, link them there and install swarmchat's command and hooks
	bash $(ROOT)/tools/linux-server.sh plugins

add-linux-host: ## Put Wheel on a new Linux host over ssh (HOST=user@box): deploy and start wheeld there, give it this checkout's plugins, list it in the CLI and the Mac app
	bash $(ROOT)/tools/snapshot-run.sh release bash tools/add-linux-host.sh "$(HOST)"

restart-server-linux: ## Run the staged wheeld on each Linux host: a running one re-executes in place and keeps its terminals; one that does not answer as the new version is rolled back
	bash $(ROOT)/tools/linux-server.sh restart

deploy-phone: ## Build the phone app, install it on the device in WHEEL_IOS_DEVICE and launch it
	bash $(PROJECT_TOOLS)/deploy-phone.sh

deploy-phone-ota: ## Build the phone app and serve it over the tailnet; open the printed page on the phone to install
	bash $(PROJECT_TOOLS)/deploy-phone-ota.sh

ios-check: ## Build the phone app for the simulator and run the iOS check scripts against it
	bash $(PROJECT_TOOLS)/ios-checks.sh

grid-motion: ## Measure a divider drag and zoom toggles on a 2x2 terminal grid (needs python3 clients/gpui/tools/build.py)
	bash $(PROJECT_TOOLS)/grid-motion.sh

idle-chat: ## Check the installed Mac app and wheeld are quiet (run after a client deploy)
	bash $(PROJECT_TOOLS)/perf-chat.sh --live

lsregister-prune: ## Unregister Wheel.app copies outside /Applications (ARGS=--dry-run to list)
	bash $(PROJECT_TOOLS)/lsregister-prune.sh $(ARGS)

icon-render: ## Render clients/gpui/AppIcon.svg into the app icon's PNGs
	cd $(ROOT) && for s in 16 32 64 128 256 512 1024; do \
		png=clients/gpui/Assets.xcassets/AppIcon.appiconset/$$s.png; \
		resvg -w $$s -h $$s clients/gpui/AppIcon.svg $$png && magick $$png -alpha off $$png || exit 1; \
	done
	bash $(ROOT)/tools/render-dev-icon.sh
