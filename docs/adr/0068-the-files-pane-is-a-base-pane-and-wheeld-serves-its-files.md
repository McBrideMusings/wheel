# ADR-0068: The Files pane is a base pane, and wheeld serves its files

A Files pane shows the files of one folder on its wheeld's machine. It is a base pane kind (`PaneKind::Files`), drawn natively by each client, because a person who never uses agents still needs to browse and edit files (ADR-0043's test).

## What it shows

The pane opens one of two ways, and an agent opens either one through the CLI:

- `wheel pane kind <pane> files --dir <path>`: a tree of `<path>` beside a viewer. The tree goes down into subfolders and never up past `<path>`.
- `wheel pane kind <pane> files --file <path>`: that one file in the viewer, with no tree.

`wheel pane open <pane> [side] --dir <path>` (or `--file <path>`) splits `pane` and opens that Files pane in one request (`pane_open`'s `files`); `--dir .` is the folder the command runs in. The side stays the positional argument, so `--dir` reads the same on `pane open` and `pane kind`.

A Files pane is in one of three modes. `--file` shows one file and cannot change it. `--dir` shows a folder that stays fixed: no path bar, and wheeld refuses `fs_set_root`. `--dir … --browse` (`PaneKind::Files.free`) shows a folder the person may move around in, with the path bar below; a pane the person opens from the UI starts free. A free folder pane's tree starts with a path bar: an up-one-folder button and the root folder (its name, then its parent dimmed) that a press turns into a field taking a typed or pasted path. Both ask wheeld with `fs_set_root { pane, path }`, which reads the path on wheeld's machine (absolute, `~`, or against the current root, `..` being up one) and makes that folder the pane's root with no file open, the way `pane kind … files --dir` does, so the new root is saved with the pane and survives a restart. A path that is missing or not a folder gets an error in the bar and leaves the root as it was. A pane a client reported unsaved edits in (`panes_dirty`) is refused with an error, and the iPhone, which holds its own edits, refuses before asking: edits are never dropped by changing folder. No native folder picker is involved, because the folder is on wheeld's machine.

The viewer picks by file:

- Text and code open in an editor with line numbers, search and syntax colours. A file over 10 MB opens read-only. A file with a NUL byte in its first 8 KB is binary and goes to the rows below.
- Markdown draws with the chat's Markdown renderer, with a toggle to its source.
- Images, video and audio draw the way the chat draws them.
- Every other file shows in Quick Look (`QLPreviewView` on the Mac, `QLPreviewController` on iOS).
- A file Quick Look cannot show gets a card with its name, size, type and date, and Open and Download.

## A file link in a chat

A click on a link to a file in an agent's chat opens that file in a Files pane beside the chat's pane, on the chat's wheeld, with the cursor on the line the link names. The client sends `pane_open` with the file and `reuse`, and wheeld chooses the pane: a one-file Files pane already right of the chat takes the new file, unless a client reports unsaved edits in it (`panes_dirty`). A folder or a path with no file behind it opens in a browser pane. A click with `links.modifier` held, or with `links.open` set to the system's app, opens the file in another app as below.

## The editors

The Mac editor is gpui-component's code editor (`InputState::code_editor`), built from the gpui-component mirror's `wheel` branch (ADR-0074) with its `tree-sitter-languages` feature on. The iOS editor is Runestone. Both are tree-sitter editors under permissive licences. Zed's `editor` crate is GPL-3.0 and Wheel is MIT, so Wheel does not link it. Both editors colour code from the shared `code.*` theme keys, so a code block in a chat and the same code in the editor use the same colours.

## wheeld is the file server

The files belong to the pane's wheeld, whichever machine it runs on. wheeld plays the part a VS Code Server or a Zed headless server plays for those editors: the client reads and writes through it, and nothing is mounted or synced.

- `fs_list { pane, path }` lists a folder's files and folders with kind, size and modified time.
- `fs_watch { pane }` watches the pane's folder, subfolders included, and sends `fs_changed` once for each settled batch of changes. The watch ends when the connection closes or the pane no longer shows that folder.
- `GET /file?pane=…&path=…` returns any file under that pane's folder over HTTP, with ranges, as raw bytes.
- `PUT /file?pane=…&path=…` with `If-Match` on the version it read writes a file. A stale version is refused with 412, so a save never overwrites a write the editor has not seen.

wheeld resolves every path, symlinks included, and refuses one that lands outside the pane's folder. The client's tree does not enforce that limit.

The editor holds the text in memory. A save sends the whole text back. When the file changes on disk, an editor with no unsaved edits reloads it, and one with unsaved edits shows a bar that offers to keep yours, take theirs or show the diff.

## Opening a file in another app

Open and Show in Finder go through one client function, which a chat file link's Command-click, card and menu use too:

- A file on this Mac's wheeld opens at its own path.
- A file on another machine's wheeld is downloaded to `~/Library/Caches/Wheel/remote/<server>/<path>` and that copy opens. Each save to that copy goes back to the host through `PUT /file`. When the host refuses a save because the file changed there, a notice offers Keep Mine, which saves the copy over the host's file, or Take Theirs, which replaces the copy with the host's file. If the host has deleted the file, both buttons say it is gone and the copy keeps its edits.
- Video and audio on another machine open as a stream, through a URL wheeld signs for a short time, so the app plays from the start without the whole file being copied.

Show in Finder appears only for a file on this Mac; a plugin's `reveal` action on another machine's file shows the copy.
