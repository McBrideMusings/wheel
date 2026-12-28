#!/usr/bin/env python3
"""A wheeld one build behind, for a check: forward 127.0.0.1:<listen> to 127.0.0.1:<upstream>,
taking the op `pane_reload` out of every `status` wheeld sends over its WebSocket. A client behind it
raises "The server was updated" (ADR-0050). Plain HTTP passes through untouched.

    tools/older-wheeld-proxy.py <listen port> <upstream port>
"""
import asyncio
import json
import struct
import sys


def older(payload):
    try:
        frame = json.loads(payload)
        if frame["ev"] != "status":
            return payload
        frame["ops"].remove("pane_reload")
    except (ValueError, KeyError, TypeError):
        return payload
    return json.dumps(frame).encode()


async def frames(reader, writer):
    """The server's WebSocket frames, which are never masked."""
    while True:
        head = await reader.readexactly(2)
        length, extended = head[1] & 127, b""
        if length >= 126:
            extended = await reader.readexactly(2 if length == 126 else 8)
            length = int.from_bytes(extended, "big")
        payload = await reader.readexactly(length)
        if head[0] == 0x81:  # a whole text message
            payload = older(payload)
            n = len(payload)
            head = bytes([0x81]) + (bytes([n]) if n < 126 else struct.pack(">BH", 126, n) if n < 65536 else struct.pack(">BQ", 127, n))
            extended = b""
        writer.write(head + extended + payload)
        await writer.drain()


async def pipe(reader, writer):
    while data := await reader.read(65536):
        writer.write(data)
        await writer.drain()


async def serve(client_reader, client_writer):
    server_reader, server_writer = await asyncio.open_connection("127.0.0.1", int(sys.argv[2]))

    async def down():
        reply = await server_reader.readuntil(b"\r\n\r\n")
        client_writer.write(reply)
        if reply.split(b" ", 2)[1] == b"101":
            await frames(server_reader, client_writer)
        else:
            await pipe(server_reader, client_writer)

    tasks = [asyncio.ensure_future(pipe(client_reader, server_writer)), asyncio.ensure_future(down())]
    await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    for task in tasks:
        task.cancel()
    await asyncio.gather(*tasks, return_exceptions=True)
    client_writer.close()
    server_writer.close()


async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", int(sys.argv[1]))
    async with server:
        await server.serve_forever()


asyncio.run(main())
