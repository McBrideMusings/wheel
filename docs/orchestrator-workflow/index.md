# How the orchestrator, inbox and tasks work

![flow](flow.svg)

## Why inbox items show up in the chat

wheeld attaches every inbox event that arrived since your last message to that message, as a `<wheel-inbox>` block. That is how the orchestrator learns what the agents did without spending tokens on a timer. The phone draws the block under your bubble as an "N inbox events" chip, expanded.

That doesn't match what you asked for. You wanted the inbox kept out of the conversation, and visible only in its own view. The attached block exists so the orchestrator can see events, but nothing requires *you* to see it in the chat.

## The parts

| Part | Where it lives | Who writes it | What it is |
| --- | --- | --- | --- |
| Inbox event | `~/.wheel/orchestrator/inbox/new/` → `cur/`, one JSON file each | wheeld | one thing an agent did: dispatched, finished, needs permission, failed, wheeld started |
| Task | `~/.wheel/orchestrator/tasks/<id>.json` | `tools/on-event` | one piece of work you handed the orchestrator, across every agent it runs in |
| Task status | inside the task file | `tools/on-event`, recomputed each event | `working`, `needs-decision`, `needs-review`, `done` |
| Phone push | Apple Push | `wheel push send --task <id>` | one notification per task, when its status becomes needs-decision or needs-review |
| Tasks view | the list button in the Orchestrator top bar | reads `tasks/` | every task with its status |

### Task status

| Status | When |
| --- | --- |
| `needs-decision` | a linked agent waits on a permission request |
| `working` | a linked agent runs a turn |
| `needs-review` | no linked agent runs, and the work isn't finished |
| `done` | you said so, or every agent ended and its PR merged or every bead closed |

## A task's life

1. You ask the orchestrator for something.
2. It sends the work with `wheel agent send <agent> "…"`. wheeld records a `dispatched` event, and `on-event` makes a task, or adds the work to the open task that agent already has.
3. The agent works. Each of its turns, permission requests and failures becomes an inbox file. `on-event` recomputes the task's status from `wheel status --json`, `gh pr view` and `bd show`.
4. When the status turns to `needs-decision` or `needs-review`, your phone gets one push for that task. While an agent belongs to an open task, wheeld sends no per-pane push for it.
5. You open the task, answer or review, and tell the orchestrator. When you say it's finished, it sets `"done": true`.

## Your expected workflow

1. **Hand off:** "Update these things in Wheel; I don't want to deal with other work."
2. **Walk away:** nothing reaches the chat. The orchestrator spends no tokens while agents work.
3. **Get pinged:** your phone shows one notification per task, when it needs a decision or is ready for review.
4. **Open the Tasks view:** see what's working, what needs you and what's done, with each task's inbox events under it.
5. **Talk about one thing:** while you discuss a topic, the orchestrator mentions nothing else.
6. **Next items:** when a topic ends, it suggests one to three tasks that need you.

## Where today differs from that

| You expect | Today |
| --- | --- |
| Inbox stays out of the chat | wheeld attaches events to your message, and the phone shows them under your bubble |
| Inbox events grouped under their task | Tasks view lists tasks. Unverified whether it shows each task's events |
| One push per task needing you | built in `on-event`. Not verified on the phone yet |
| Orchestrator only routes | wheeld now blocks its edits and non-`wheel` shell commands. Its own folder is also blocked, because the path contains `.wheel/` |
