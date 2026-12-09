# Desk: an alternative view of the orchestrator

Status: design, ready to build as an alternative view. It does not replace Orchestrator mode as built in wheel-zxts. Both views read the same files and feeds.

Mockups: the "Wheel orchestrator flow" artifact. The Mobile page's Desk v2 row covers the phone; the Mac page's "Orchestrator on desktop" row covers the Mac. The images below are renders of those boards.

Related: `docs/orchestrator-redesign/index.md` (the design wheel-zxts built), ADR-0054 (the orchestrator is an ordinary agent pane whose workflow lives in its folder).

## 1. What it is for

You work on one problem at a time with one orchestrator. Agents never interrupt that conversation. Everything that needs you waits in an Inbox until you choose to look. Work is organized as topics. A topic is one conversation plus, when there is something to track, one current-state document. It can span several repos.

Desk changes how this is presented and navigated, not the workflow. The workflow stays in guidance files in the orchestrator's folder.

## 2. Concepts

| Term | Meaning |
|---|---|
| Topic | A unit of work. It has a chat with the orchestrator and optionally a doc (`threads/<id>.md`). It has its own space for the panes it uses. One topic is active at a time (`threads/current`). |
| Topic doc | The topic's current state: title, repos, where it stands, decisions (picked in place), notes. It never keeps history. It shows only the latest state. Not every topic has one. |
| Topic chat | The topic's conversation with the orchestrator. On desktop it is the lead chat column; on the phone it is the topic's sheet or full screen. |
| Topic space | A wheel space owned by the topic. It holds the doc pane and mirrors of agent panes. It is hidden from the Spaces list. |
| Inbox | Everything waiting on you, from any agent. One list for the whole daemon. |
| Archive | Topics you are done with. Out of the sidebar, searchable, reopenable, deletable. |

### Inbox kinds

There are five kinds. A prototype or plan to review is a Decision with an attachment.

| Kind | What it asks | Answered |
|---|---|---|
| Decision | Pick between options, or approve a plan or prototype | In the topic doc, or from the Inbox item |
| Permission | Allow an agent to run something | In the Inbox row: Allow / Deny |
| Review | Read a result (diff, write-up) and accept or send back | Opens its topic |
| Blocker | An agent cannot continue without you | Opens its topic, or Start topic |
| Update | Something finished; nothing to answer | Read only; collapsed into one row |

![Taxonomy](images/taxonomy.png)

### Inbox items and topics

Not every item belongs to a topic.

- **Agent started by the orchestrator for a topic:** its items carry that topic's id. The item's subtitle names the topic. The topic's row shows an orange count of its items.
- **Agent you started yourself in Spaces:** its items have no topic. The subtitle names the agent and space and says "no topic". A permission is answered in the row. Anything bigger has a **Start topic** action.
- **Updates:** need no topic.

## 3. Rules

1. **Nothing enters a topic chat unless you send it.** No agent message, inbox block or banner is ever injected into the conversation. The agent reads an Inbox item only when you open it or send it.
2. **One topic is laid out at a time.** Selecting a topic swaps the chat and the space together. The topic you left is kept as it was.
3. **The sidebar is the Inbox and Topics.** It never becomes a tab strip. It can be hidden. When hidden, a dot on the sidebar button means the Inbox has items.
4. **The orchestrator fills the topic space; you may change it.** It adds the doc pane when there is something to track and mirrors when it dispatches work. It removes panes that stop being useful. The topic space is a normal wheel space with the usual pane controls.
5. **The topic chat is not a pane.** It cannot be closed, split or moved. It is drawn distinctly: darker, no pane frame, the topic name as its header.
6. **The doc is not editable in place.** Parts of it may be HTML, diagrams or prototypes, and there is no editor. Long-press (phone) or right-click (Mac) any element and choose Give feedback. The composer gets a chip for that element. No comment history is kept.
7. **Archiving is yours.** The orchestrator may suggest it in the chat; it never archives on its own. Delete exists only in the Archive and asks first.
8. **The home composer always starts a new topic.** It has no history. If the text matches an open topic, the orchestrator offers to continue there instead.

## 4. Phone

![Desk home](images/dk2-home.png) ![New topic](images/dk2-new-topic.png) ![Topic doc](images/dk2-topic.png)

- **Desk home:** a large title. It has two sections, **Inbox** (top items, "N more") and **Topics** (open topics, each with its Inbox count), then **Archive**. The composer starts a new topic.
- **Topic:** the doc, with the conversation as a sheet. The sheet has three heights: bar, half, and full screen. **Doc** in the nav bar returns to the document.
- **Topic without a doc:** full-screen chat with no Doc button. Doc appears when the orchestrator adds the first thing worth tracking.
- **Switch topic:** tap the topic name in the nav bar. A sheet lists topics, New topic, and Desk home. Saying "switch to …" does the same.
- **Give feedback:** long-press an element, choose Give feedback, and the composer gets a chip. The menu is Copy and Give feedback; there is no Edit.

![Full-screen chat](images/dk2-chat-full.png) ![Topic without a doc](images/dk2-chat-only.png) ![Switch topic](images/dk2-switch.png)

![Conversation](images/dk2-margin.png) ![Mark an element](images/dk2-mark.png)

## 5. Mac

Desk is drawn in the existing wheel window: same toolbar, pane headers, agent pane rendering (tool rows, composer, footer), web pane and status bar. It is a presentation of Orchestrator mode, chosen from the existing mode menu.

![Lead chat as a column](images/dd1-lead-column.png)

There are three parts, left to right:

1. **Sidebar: Inbox and Topics.**
   - Inbox rows show title, kind and topic (or "no topic"). Permissions get Allow / Deny in the row.
   - Topic rows show status and an Inbox count.
   - The footer has **New topic** and **Archive**.
2. **Topic chat:** the docked lead chat column (option A, the chosen layout). When the topic space is empty, the column takes the full width.
3. **Topic space:** the topic's panes, with normal controls.

Option B, the lead chat as a pinned pane inside the space, was considered and rejected. The chat moves between topics and competes with content for space.

![Option B](images/dd2-lead-pane.png)

![Sidebar hidden](images/dd3-collapsed.png) ![No space](images/dd4-no-space.png)

**Archive:**
- **Archive a topic:** right-click the topic and choose Archive topic. The orchestrator files the doc, stops the topic's waits and closes its space.
- **Archive panel:** the footer button opens a search panel. Select a topic, then Reopen or Delete.

![Archive a topic](images/dd5-archive-topic.png) ![Archive](images/dd6-archive.png)

## 6. Architecture

Desk and the current Orchestrator view share all data. Desk adds a sidebar, topic switching and the docked chat rendering. With the sidebar hidden and the topic space ignored, it shows what the current view shows.

### Shared state (exists today)

| State | Where | Used by Desk as |
|---|---|---|
| Orchestrator agent pane | ordinary agent pane, workflow in `~/.wheel/orchestrator` (ADR-0054) | The topic chat column. `tools/switch` already moves the pane's session to another topic. |
| Active topic | `threads/current` in the orchestrator folder | Which topic is selected. It is global, not per client: switching on the phone switches the Mac. |
| Topic doc | `threads/<id>.md` (front matter `title:`, body) | The doc pane's content, and the Topics list. Readers: `clients/gpui/src/topic.rs`, `apple/iOS/Sources/TopicNotesSheet.swift`. |
| Inbox | `wheelhouse.queue` feed (`plugins/wheelhouse/src/beads/queue.rs`), fed by `[[hook]]` Maildir writes (`daemon/src/hooks.rs`) | The Inbox section. Readers: `clients/gpui/src/queue.rs`, `apple/iOS/Sources/QueueSheet.swift`. |

### Additions

1. **Topic on Inbox items.**
   - The queue feed's items get a `topic` field (empty for none).
   - An agent the orchestrator starts for a topic carries the topic id. One way is an env var like `WHEEL_TOPIC`, recorded on what it files, so its items and beads are tagged.
   - The feed adds a per-topic count.
2. **Topic space.**
   - `threads/<id>.md` front matter gains `space:`, naming a space the topic owns. The orchestrator creates it when it first needs a pane for the topic, using `wheel pane split | kind | start` and `wheel artifact new`.
   - Topic spaces are hidden from the Spaces list.
   - Selecting a topic shows its space to the right of the chat column. Check whether wheeld keeps a space's layout while it is not shown. If it does, switching is only `threads/current` plus showing the space. If not, that is the one new piece of daemon state.
3. **Lead flag.** The orchestrator pane is drawn as the docked column by the Desk client and as a normal pane by the current view. Nothing is stored differently. If a flag is needed, it is a pane property, not a new pane type.
4. **Archive.**
   - Archive moves `threads/<id>.md` to `threads/archive/<id>.md`, records `archived:` in its front matter, and closes the topic space. It keeps the transcript.
   - Reopen moves it back.
   - Delete removes the doc, the space and the topic's session transcript, after confirmation.
   - These are files plus `wheel` commands, so they can be orchestrator tools (`tools/archive`, `tools/reopen`, `tools/delete`) called by the client. They are not new daemon features.
5. **Pull-only Inbox.**
   - The daemon no longer injects anything: the orchestrator concept was removed in wheel-zxts.1, and hooks only write the Maildir.
   - Check the orchestrator folder's `UserPromptSubmit` hook. Desk requires it not to attach queue items to your messages.
   - Items reach the agent only when you open or send them.

### What stays guidance, not code

These stay in `CLAUDE.md` and `tools/` in the orchestrator folder:
- when to make a topic, and offering to continue a matching one;
- what goes in the doc;
- when to add or remove panes in the topic space;
- when to suggest archiving;
- how to word Inbox items.

### Client work

- **Mac (`clients/gpui`):**
  - Desk presentation of Orchestrator mode: sidebar (Inbox, Topics, footer), docked chat column, topic space area;
  - Allow / Deny in the row;
  - topic context menu (Archive topic);
  - Archive panel.
- **Phone (`apple/iOS`):**
  - Desk home (Inbox, Topics, Archive);
  - topic screen (doc plus sheet with three heights, or full-screen chat when there is no doc);
  - switch sheet;
  - Give feedback on long-press.
- **Both:** keep the current Orchestrator view working. Desk is an alternative, chosen in the mode menu or a setting.
