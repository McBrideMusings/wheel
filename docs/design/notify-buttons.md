# Notify buttons

The sender of a `wheel notify` toast chooses its buttons, a button can call into other
functionality, and Copy is a small icon every toast has without being asked for.

## Settled

- Sender picks the buttons: the agent or script that sends the toast names them.
- Copy: a small copy icon on every toast, never declared by the sender.
- 1A: a button runs a command the sender wrote, on the wheeld that received the toast.
- 2A: a toast has only the buttons its sender asked for. `--button focus` and `--button close` name the
  client's own Focus pane (this client only) and Close pane (asks first). `--pane` alone adds no button.
- 3A: a command runs out of sight, in the folder `wheel notify` was called from. The toast closes on
  success; a failure shows a red toast with the button's name and the error's last line.
- 4D: two rows whenever a toast has buttons: message with the copy icon and close on top, buttons
  underneath. A long message wraps. A toast with no buttons is one row.
