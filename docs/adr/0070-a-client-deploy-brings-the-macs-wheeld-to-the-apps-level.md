# ADR-0070: A client deploy brings the Mac's wheeld to the app's level

`make deploy-client` and `make deploy-dev` leave the Mac's running `wheeld` alone when it is at the installed app's compatibility level (ADR-0050), and restart it on the app's bundled version when it is not. The app refuses a `wheeld` at another level and shows nothing of its spaces, so a deploy that installs an app across a level change and leaves the server where it was leaves the person with no Wheel until someone runs `make restart-server`. Linux hosts were already restarted by every deploy (ADR-0058, ADR-0069); this gives the Mac the same outcome, only when the level makes the old server useless to the new app.

`tools/install-app.sh` runs `tools/match-server-level.sh <installed app>` after the swap. It reads the bundled level from `Compat` in the app's `WheelDaemon.plist` (`wheeld --compat`, written by `clients/gpui/tools/embed-wheeld.sh`) and the running one from `wheel status --json`'s `compat` (0 when a `wheeld` from before levels sends none), and on a difference runs the installed app's `wheel-server.sh restart`. That restart re-executes `wheeld` in place (ADR-0063), so terminals keep running and agents restart. `wheel restart`, which `wheel-server.sh` sends, skips the CLI's level check and reads its reply as raw JSON: a restart is how a `wheeld` at another level reaches this one, so it is never refused for the level it is moving off.

A deploy whose level is unchanged still leaves the server alone, and the app still offers Restart Server when only the source differs (ADR-0020).

The alternative was the app restarting its own `wheeld` at launch when the bundled level differs. It was not taken: every launch of a newer app, an install by hand included, would restart the person's agents unasked, where this restarts them only in a deploy the person or their agent started.

Supersedes ADR-0020's rule that a client deploy never restarts the server, for a deploy that changes the compatibility level.
