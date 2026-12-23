# Wheel

A native macOS and iOS agent development environment: a grid of panes (terminals, agent chats, web views) per project, one space per project, all state held by a Rust daemon.

## Language

### Domain

**Session**:
A named, ordered group of spaces, held by the daemon. A Mac window or a phone shows one at a time.

**Space**:
A named split tree of panes. A space holds no directory; each pane has its own. Every space is in exactly one session.
_Avoid_: tab, workspace

**Project**:
The nearest folder with a `wheel.toml` above a pane's directory, else the git root above it, else the folder itself. An artifact, plugin or title button opened in a pane shows that pane's project, configured by its own `wheel.toml` and every one in a folder above it, over the machine's, the nearest winning a name (ADR-0079).
_Avoid_: workspace

**Window**:
A Mac window showing one session at a time, picked from its dropdown, with one of that session's spaces shown. The Mac app stores windows; the daemon knows none.

**Background session**:
A session no Mac window shows. Its spaces keep running and it is listed in the menu bar item.

**Client view**:
What one attached client shows: for each window, a session, its shown space and that space's shown pane. Each client owns its own; the daemon reports it but never sends it to another client.

**Server**:
A wheeld a client is paired with, named by its label and keyed by its `host.id`. A client may be paired with several; each holds its own sessions.
_Avoid_: machine (the `~/.wheel/wheel.toml` scope), host

**Pairing code**:
The JSON a phone scans or pastes to connect: the daemon's address, a one-time token and the certificate fingerprint.

**Agent pane**:
A pane that owns one agent and shows its conversation as a chat. Every agent in Wheel is one.
_Avoid_: lead, agent card

**Pane picker**:
What an empty pane shows: quick buttons for Terminal, each agent and Browser, a search field that has the keys from the moment the pane is empty, and one list of every plugin pane and artifact of the space and, on the Mac, every `[[bookmarks]]` entry of the pane's folder, ranked as the field is typed in. Return with nothing typed opens Terminal.
_Avoid_: artifact palette, chooser
_applies-to_: clients/gpui/src/pane_picker.rs, apple/iOS/Sources/PanePickerView.swift

**Agent**:
One coding agent's run in an agent pane, with an id like `w3179`. It survives restarts of its OS process.
_Avoid_: session

**Voiced agent**:
The agent voice mode talks to: the one `agent_voice` names while its connection holds the `voice` lease. It writes its full reply into the chat as for typed text.
_Avoid_: voice agent (that is the other one)

**Voice agent**:
A tool-less process of the voiced agent's harness, on that harness's voice model (Claude: `haiku`), that wheeld runs while voice mode is on and that speaks for the voiced agent: a sentence or two on each message the person sends and on each finished reply, and at most a short line on what the voiced agent writes or runs partway through its turn. It is no pane, no agent and never resumed; what it says streams to the voice lease holder as `voice_said` and never enters the transcript (ADR-0059).
_Avoid_: speaker, narrator

**Artifact**:
A page a pane can show, defined by one `[artifacts.<name>]` entry in a `wheel.toml`.
_Avoid_: manifest, artifact.toml, plugin
_applies-to_: daemon/src/artifacts.rs

**Static artifact**:
An artifact whose page is HTML or Markdown on disk and which runs no process of its own.
_Avoid_: plain artifact

**Scope**:
Which `wheel.toml` holds an artifact's entry: `project` (the pane's project's, or one in a folder above it) or `machine` (this machine's, `~/.wheel/wheel.toml`).
_Avoid_: repo, local, shared

**Refresh**:
An artifact's optional command, which the daemon runs in the project of the space's first pane to write the pane's data. It runs without a permission request.
_applies-to_: daemon/src/refresh.rs

**Data directory**:
The directory a web pane serves under `data/`: the pane's own `<instance>/panes/<pane>/`, or a post's folder.

**Post**:
An artifact whose folder holds only data, drawn by the page of the artifact its entry names as `renderer`.

**Renderer**:
An artifact whose page draws a post's data.

**Built-in**:
An artifact embedded in wheeld and installed into the machine scope from Settings › Artifacts.
_Avoid_: bundled artifact, core view

## Relationships

- A **Session** has one or more spaces; a **Space** has one or more panes; an **Agent pane** owns exactly one **Agent**
- An **Artifact** has exactly one **Scope**; a web pane shows one **Artifact** and owns one **Data directory**
- A **Post** names exactly one **Renderer**; a **Renderer** draws many **Posts**
