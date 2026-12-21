# ADR-0079: A pane reads every wheel.toml above its folder

A pane's configuration is every `wheel.toml` from its project's folder up to the filesystem root, laid over this machine's (`~/.wheel/wheel.toml`, or the file `wheeld` was started with `--machine-file`). A folder nested inside another project gets the outer project's artifacts, buttons, bookmarks, stream groups, hooks, external backends, settings and plugin packages without copying them, and adds or overrides its own.

wheeld reads the machine's file first, then the project files farthest first, so the file nearest the pane wins a name: an artifact, title button, external backend, stream group or plugin package of the same name or id, a bookmark of the same URL, a setting of the same key. One function lists the files (`project_files` in `daemon/src/spaces.rs`), and every reader that merged the project's file over the machine's folds over that list. The folder holding the machine's file is never read as a project folder.

The project itself stays what ADR-0072 says: the nearest folder with a `wheel.toml`, else the git root, else the folder. It is where a new entry or a project setting is written, where a title button's or plugin button's command runs, and what `WHEEL_SPACE_DIR` names. An entry already in a file farther up is changed in that file: removing or promoting it rewrites the file it is in.

An entry is read against the folder of the file that writes it. An artifact's relative `path` names a folder beside that file, a project file's artifact `command` runs in that file's folder, and a project file's hook runs in its file's folder, so a parent's entry works the same from every folder below it. A machine artifact's command still runs in the pane's project, as ADR-0025 and ADR-0044 have it.

A nearer file hides an artifact a farther project file declares with `[artifacts.<name>]` holding `enabled = false`; the name is then neither listed nor resolved in that folder and below. A title button is hidden with its own `hidden = true`. Only the machine's file may give a hook `decide = true` or a title button a `state` command, however many project files are above.

Plugin backends that read `wheel.toml` themselves (ADR-0044) are told the machine file and the project's folder as before; reading the files above that folder is the plugin's own work.

Alternatives considered: an `include` or `extends` key naming the parent file (every nested project would repeat it, and a parent could not reach a folder that forgot it); merging only the nearest file and the git root's (two levels again, one higher); merging the keys of a table that two files both write (ADR-0044 replaces a table whole, so a nearer file can say exactly what applies without inheriting keys it cannot see).
