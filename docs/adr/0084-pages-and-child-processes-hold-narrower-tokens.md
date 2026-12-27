# ADR-0084: Pages and child processes hold narrower tokens, and a page runs only its own script files

A page wheeld serves can run shell commands (`.wheel/run`, ADR-0016) and open agents, and every process wheeld started held the one client token, so an agent could answer its own permission request. Three limits separate them.

**A page's token.** A browser that opens a page with `?token=` is given a cookie holding a token for that pane alone, never the token it came with: cookies are not scoped to a port, so a browser sends one to anything else on the same host. The page's token opens `/artifacts/<pane>/` and nothing else. One given to a paired device stops with the device's revocation. The apps send their own credential as a bearer header and are unchanged.

**A child's token.** `WHEEL_TOKEN_FILE` in a terminal, an agent, a page's command, a refresh, a hook, a strip, a stream and a plugin backend names a file beside the token file (`token.pane.<id>`, `token.plugin.<id>`, `token.other`), so a backend that keeps files beside it still finds them. The token says which pane or plugin it was made for. With it a process does what the client token does, except:

- answer a permission request, change an agent's permission mode or sandbox, or type into a terminal whose agent waits on the person;
- issue a pairing code, let a revoked device back in, or set what lets a device reach wheeld (`remote.listen`, `server.tailnet.enabled`, `server.tailnet.allow`);
- act as another caller: report a pane's status, invoke a plugin action, run a notification's button or read a feed as a pane that is not its own, open another pane's page, or, for a backend, use another plugin's stored values.

Opening panes, running commands in them and sending to other agents stay open to agents, which is how one agent manages others. `[backend] needs` limits `wheel/call` alone: a backend runs `wheel` with a child's token. A command a backend starts in a pane holds that pane's token, which is not limited to the plugin's stored values.

A terminal whose agent reports `needs_you` waits on the person until a caller that is not a child presses a key that can answer it (focus, mouse, arrows and the terminal's own replies are none) or sends it a message, or the agent exits. A report of another status does not end the wait, and wheeld keeps the list in a file (`waiting-on-person`) across a restart. A page's Send is typed as a child's is, whoever holds the page's token, since a page's script sends with no act of the person: it types nothing into a waiting terminal and ends no wait.

This stops a program from doing these things through `wheel`. It is no sandbox: a child runs as the person and can read the token file, so what keeps an agent from that file is its harness's own permission rules.

Both tokens are a SHA-256 over what they name and the client token, so wheeld stores neither, both outlive a re-exec, and a new client token ends both.

**A page's script.** Every document wheeld serves from its own address carries `Content-Security-Policy: script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; object-src 'none'; base-uri 'self'`: script comes from files of that address, so text a page writes into itself runs nothing and no script is fetched from another site. A page file opts out with `<meta name="wheel-scripts" content="any">`, which wheeld reads from the file it serves. A plugin backend opts out by sending a `Content-Security-Policy` header of its own. A browser pane's page is its site's and gets no header from wheeld.
