# ADR-0073: Device-local plugin values live in the client

A plugin pane's script runs in each client and its state lives in that client's memory (ADR-0022, ADR-0041), but the only place a script could save a value was `wheeld`'s store (ADR-0071), which every client reads. A value that belongs to one device (a box's position on this phone, a volume, the device a pane shows here) then moved the same box on every other device showing the pane.

The feed `wheel.local` and the actions `wheel.local.put` and `wheel.local.delete` are answered by the client that runs the script and are never sent to `wheeld`: the Mac client keeps them in a JSON file, the iPhone app in another. Their shapes match `wheel.store`'s (params `{key}`, entries `{key, value}`), minus scopes, secrets and expiry, because one device holds them for one pane. A value is keyed by the server, the plugin, the pane and the key, and goes when the client sees the pane gone from every space it holds.

`wheeld` stays the place for what every device shares (`wheel.store`, ADR-0071). It has no per-device scope: it cannot say which device is asking, and a value only that device reads has no reason to leave it.
