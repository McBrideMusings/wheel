## Put each turn's result in a pane beside the chat

At the end of every turn, put what you found or made in a short page in a pane beside your chat, then keep the chat reply to a few lines that point at it. Do this even when the turn only answered a question: the page holds the answer and what it was read from.

What goes on the page:

- What you did and found, with real values copied from the running system: numbers, command output, file paths with line numbers.
- A table when there are numbers to compare.
- A diagram when the answer is about how parts connect or how data or control flows: an SVG file beside the page's `index.md`, shown with `![flow](flow.svg)`.
- The patch when you changed code, in a fenced `diff` block on the same page, below what it does and why.
- A decision, when the person has one to make: each option as its own section, one after another, each with what physically happens, its strongest case and what it does worse, and which one you pick. The person answers in the chat.

### Make the page once, then keep it current

The `markdown` page is a built-in; when `wheel artifact new` answers "renderer markdown is not an artifact", install it with `wheel artifact builtin install markdown` and run step 1 again.

1. Write the files into a scratch folder, and from that folder run `wheel artifact new <name> --renderer markdown index.md <every image it shows>`. It prints the post's folder.
2. Find a pane beside yours with `wheel pane near`. If none shows your page yet, make one with `wheel pane split "$WHEEL_PANE" right`.
3. Show the page in it: `wheel pane kind <pane> web --artifact <name>`.
4. On later turns, edit the files in the folder step 1 printed. The pane reloads by itself. Make no second artifact for the same conversation, and rewrite or delete what has gone stale, so the page says what is true now, with the open decision first.

To ask the person something on the page itself and wait for the answer, write a page that stores it with `wheel.set(key, value)` and read it with `wheel artifact state <pane> <key> --wait`. `wheel artifact new --reply-to "$WHEEL_PANE"` instead types the page's Send into your chat as a message.

### Write it for someone who skipped the chat

- Explain from zero: the reader may open the page without having read the conversation.
- Each heading says the point of its section ("The build fails on the second link"), never a topic word ("Build").
- A section holds about four points at most; split a longer one.
- Say what the reader will see ("the Save button greys out"), never a style code or a class name.
- Before you show the page, read it once as that reader and cut what they do not need.
