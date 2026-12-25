---
applies-to: ["daemon/src/voice.md", "daemon/src/claude.rs", "daemon/src/codex.rs", "daemon/src/leases.rs"]
---

# ADR-0055: Voice mode adds the voice line to each turn of the agent it talks to

The design is `docs/voice-mode/index.md` (§3, §6).

While a connection holds a `voice` lease and has named an agent with `agent_voice`, wheeld adds the voice line (`daemon/src/voice.md`: the reply is read aloud, so answer in a few short spoken sentences, summarize code and output, and put what must be seen in an artifact shown with `wheel agent card`) to each of that agent's turns as hidden context. Each client's call holds a key of its own (`voice.<id>`), so several connections can each have a call, and one never takes another's. A connection's mark clears when it names none, when it holds no voice key any more (it released it, or another connection took it back), when it closes, and when the agent ends; the line stays on an agent while any call talks to it. It sits on the agent, not its process, so a restart or another conversation keeps it. `status` names the agent of the latest call as `voice`, and `wheel agent voice <agent>` holds a lease and the mark until it is stopped.

A Claude agent takes the line through the `UserPromptSubmit` hook wheeld registers in `initialize` for every Claude process: each prompt fires it, a message sent while a turn runs included once the agent takes it in (checked on Claude Code 2.1.330), and wheeld answers with the line as `additionalContext` while the agent is voiced and with nothing otherwise. The line never shows in the transcript, and the person's message stays as they sent it.

A Codex agent takes the line as an `application` entry of `additionalContext` on `turn/start` and `turn/steer`, and an empty set while it is not voiced (checked on Codex 0.174.0: the model follows it and the user message stays as sent).

When the person stops a reply before it is all read, the client says so with `agent_voice_heard`, naming the last full sentence read, and the voiced agent's next turn carries that once, beside the line and by the same route, so it does not take the rest as heard.

This narrows two earlier rules. ADR-0054's "wheeld attaches nothing to the person's message" allows this one addition, made only while the person is in voice mode with that agent. ADR-0017's "the brief holds no instruction about how an agent should behave" allows the voice line, because how long a spoken reply may be is what voice mode needs to work, not the person's taste; `wheel guidance show` prints the line under its own heading so the person can read what the agent is told.

A line in the brief was ruled out because the brief is fixed when the process starts and could not be cleared when voice ends. Prefixing the person's message was ruled out because it would show in the transcript and change what they sent.
