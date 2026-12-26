# ADR-0015: A pairing code carries a one-time token that a phone exchanges for its own credential

Pairing issues a token that works once and expires after five minutes. The phone presents it with the certificate fingerprint it pinned and receives a credential that belongs to that device; the Devices tab lists devices and revokes one without touching the others. The token in the daemon's token file is for local clients, and the remote listener does not accept it.

The device is kept once it presents that credential; one that has not within the token's five minutes is removed. A credential unused for 30 days is refused and its device removed, where a connection held open counts as use. A file link signed with it works on the same kind of listener only, ends with the device, and lasts 12 hours at most and 10 minutes unasked.
