# ADR-0083: A pane offers a live feed of itself

Ghost watches and drives an app through a feed the app offers: JPEG pictures over one web request, labelled with time, pointer and held input, plus requests for clicks and keys. Ghost keeps the recent pictures in memory and writes files only on request. An app pictures itself, so no macOS screen recording is used.

In Wheel the feed is per pane: `GET /feed/<pane>/feed` and `POST /feed/<pane>/input` on wheeld's HTTP address, with the same token as everything else. `app` in place of the pane is the Mac app's whole window, which is watched only. wheeld holds only the newest picture. The app that shows the pane sends the pictures (`PUT /feed-picture/<id>`) while someone reads the feed, so nothing is captured when nobody watches, and a slow reader skips pictures instead of queueing them. Nothing in wheeld or the app is specific to Ghost: any reader of the feed works.

On the Mac, a pane no window can picture (in a space no window shows, or on a wheeld no window of the app shows) is drawn in a window nobody sees, as `wheel pane shot` draws it, and fed from there for as long as someone reads; its commands act on that same page. The feed ends when a window takes the pane, and asking again is answered by that window. `app` needs a window that shows the wheeld.

A browser pane runs one browser on the Mac and another on the iPhone, so each has its own feed: `/feed/<pane>` is the Mac's and `/feed/<pane>/phone` the iPhone's. The iPhone sends only while Wheel is open with that pane on screen, shows a red frame and a Stop Watching button, and takes no input, because iOS gives an app no way to make a touch the page trusts. It offers with its own op, so it never offers to a wheeld that would take it for the Mac.

What a watcher cannot see in the pictures it reads from the page: `wheel pane eval --frame` runs a script inside a frame of a browser pane's page, a frame from another origin and its logged-in state included, on the Mac or the iPhone.

A feed never types into an agent's chat (ADR-0054). Key values and input are never logged.

The feed's format is described in ghost's `docs/live.md`.
