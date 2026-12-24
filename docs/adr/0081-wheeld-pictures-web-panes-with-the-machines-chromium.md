# ADR-0081: wheeld pictures web panes with the machine's Chromium

`pane_render` (`wheel pane render`) pictures a web pane, a browser pane and a plugin page pane with no client attached: wheeld starts the Chromium its machine already has, with no window, opens the pane's page at the size, scale and profile asked for, and keeps the PNG. A web or plugin pane is opened at wheeld's own `/artifacts/<pane>/`, as a client opens it. A browser pane is opened at its home, since wheeld is never told where a client's browser went.

wheeld runs the first of: the program `WHEELD_BROWSER` names (`none` turns web renders off), a `chrome-headless-shell`, `chromium` or `google-chrome` on the login shell's PATH, Google Chrome or Chromium in a Mac's Applications, the newest Chromium in Playwright's cache. It downloads and keeps none. With none found, the render answers "no renderer: <why>" and says how to install one. This is an exception to ADR-0013: a program Wheel neither ships nor is an agent, needed by this one command.

Each picture is its own browser process with a new, empty profile, driven over the DevTools protocol on two inherited pipes, so no debugging port is open and the browser ends when wheeld does. WebGL and WebGPU draw with SwiftShader, Chromium's software renderer, on every machine: a canvas draws with no GPU, two machines with one Chromium version draw it alike, and no GPU driver is loaded into the picture. SwiftShader is behind `--enable-unsafe-swiftshader` because it compiles the page's shaders with a JIT; a browser pane's page runs that in Chromium's sandboxed GPU process, in a profile that holds no login. Two pictures run at once; each has 60 s beyond the wait asked for.

The picture is taken when two pictures 700 ms apart are the same and no request has started or finished for 500 ms, or after 12 s of a page that keeps changing, and never while the page is one flat colour: a page still flat at the deadline is an error. `--wait` leaves a page longer. The page's errors come back with the picture.

The pixels are Chromium's, not the client's WebKit: on Linux the system font and font smoothing differ, `-apple-system` and SF Symbols do not exist, CSS and JavaScript that WebKit and Chromium treat differently show Chromium's way, and the page gets no login, cookie or storage a client's browser holds. `pane shot` remains the picture of what a client draws.

This supersedes ADR-0076 where it says a web or browser pane is not renderable headlessly, and ADR-0080 where it says wheeld draws no plugin page. A plugin pane a script draws is still drawn as ADR-0076 says.

WebKit on every machine was the other candidate. It would draw what the clients draw, but `WKWebView` needs AppKit linked into wheeld (ADR-0039), WebKitGTK is a system package the Linux hosts do not have and draws no WebGPU, and the two would not match each other.
