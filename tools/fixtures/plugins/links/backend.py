"""A link provider fixture: action `preview` answers a card for https://example.test/<word> and
for a *.txt path, declines `.../none`, fails `.../fail`,
answers `.../slow` after 12 s, and counts its calls in the card."""
import json
import sys
import time

calls = 0


def send(message):
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


while True:
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        if not line.strip():
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    message = json.loads(sys.stdin.buffer.read(length))
    method, reply = message.get("method"), {"jsonrpc": "2.0", "id": message.get("id")}
    if method == "initialize":
        send({**reply, "result": {"feeds": [], "actions": ["preview"]}})
    elif method == "shutdown":
        sys.exit(0)
    elif method == "action/invoke":
        calls += 1
        address = message["params"]["args"]["address"]
        if address.endswith("/slow"):
            time.sleep(12)
        if address.endswith("/fail"):
            send({**reply, "error": {"code": -32000, "message": "told to fail"}})
        elif address.endswith("/none"):
            send({**reply, "result": None})
        else:
            cwd = message["params"]["caller"]["cwd"]
            send({**reply, "result": {"title": address, "lines": [f"call {calls}", f"in {cwd}"],
                                      "badges": [{"text": "open", "tone": "success"}]}})
