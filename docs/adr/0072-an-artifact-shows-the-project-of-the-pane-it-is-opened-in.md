# ADR-0072: An artifact shows the project of the pane it is opened in

Supersedes ADR-0019.

A space holds no directory; each pane has its own, and a space's name follows its first pane's folder until someone renames it. A project is the nearest folder holding a `wheel.toml` above a pane's directory, else the git root above it (a linked worktree resolves to its repo), else the folder itself. An artifact, plugin or title button asked for in a pane shows that pane's project: its refresh command runs there with `WHEEL_SPACE_DIR`, and a request that names a folder instead of a pane gets that folder's project. A request that names a space gets the project of the space's first pane's folder, home when it has none.

A machine artifact is one page and one command for every pane, and each pane gets its own project's data from it. No artifact shows another pane's data, and no artifact has a picker, dropdown or setting for anything the pane's directory already says. Any other choice a page would offer is a default the page takes from that context.

A split copies the named pane's directory; a new tab or space starts in the focused pane's directory, home when none is focused. An empty pane shows its directory as a line above the search field; pressing it opens the folder chooser, and choosing a folder sets the pane's directory and lists that folder's project. A terminal or agent pane's directory is where it runs: it cannot be set from the line. ⌘L moves it: a shell at its prompt is sent `cd`, and otherwise what the pane runs is ended and started again in the new folder.
