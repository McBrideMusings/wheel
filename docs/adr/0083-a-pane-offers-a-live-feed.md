# ADR-0083: A pane offers a live feed of itself

Ghost watches and drives an app through a feed the app offers: JPEG pictures over one web request, labelled with time, pointer and held input, plus requests for clicks and keys. Ghost keeps the recent pictures in memory and writes files only on request. An app pictures itself, so no macOS screen recording is used.

In Wheel the feed is per pane: `GET /feed/<pane>/feed` and `POST /feed/<pane>/input` on wheeld's HTTP address, with the same token as everything else. `app` in place of the pane is the Mac app's whole window, which is watched only. wheeld holds only the newest picture. The Mac app that shows the pane sends the pictures (`PUT /feed-picture/<id>`) while someone reads the feed, so nothing is captured when nobody watches, and a slow reader skips pictures instead of queueing them. Nothing in wheeld or the app is specific to Ghost: any reader of the feed works.

A feed never types into an agent's chat (ADR-0054). Key values and input are never logged.

The feed's format is described in ghost's `docs/live.md`.
