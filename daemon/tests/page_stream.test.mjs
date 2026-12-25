// page_stream.js's byte handling: frames split across reads, and the SPS rewrite that keeps WebKit
// from holding frames back.
//   node --test daemon/tests/page_stream.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const context = { Uint8Array, DataView };
context.globalThis = context;
runInNewContext(readFileSync(new URL("../src/page_stream.js", import.meta.url), "utf8"), context);
const { Reader, units, lowLatencySPS } = context.wheelStreamParts;
const hex = (b) => Buffer.from(b).toString("hex");

const frame = (type, payload) => {
  const head = Buffer.alloc(5);
  head[0] = type;
  head.writeUInt32BE(payload.length, 1);
  return Buffer.concat([head, Buffer.from(payload)]);
};

test("frames come out whole however the bytes are cut", () => {
  const sent = [frame(1, [1, 2, 3]), frame(3, Array(300).fill(7)), frame(2, [])];
  const all = new Uint8Array(Buffer.concat(sent));
  for (const size of [1, 2, 4, 5, 6, 100, all.length]) {
    const got = [];
    const reader = new Reader((type, p) => got.push([type, p.length]));
    for (let at = 0; at < all.length; at += size) reader.push(all.slice(at, at + size));
    assert.deepEqual(JSON.parse(JSON.stringify(got)), [[1, 3], [3, 300], [2, 0]], `pieces of ${size}`);
  }
});

test("Annex-B splits on both start codes", () => {
  const got = units(new Uint8Array([0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 8]));
  assert.deepEqual([...got].map(hex), ["6709", "6808"]);
});

// The SPS a VideoToolbox encoder wrote, and ffmpeg's rewrite of it with max_num_reorder_frames 0.
test("an SPS with no reorder limit gets one, once", () => {
  const sps = new Uint8Array(Buffer.from("27640032ac56804c0149e6a4", "hex"));
  const fixed = lowLatencySPS(sps);
  assert.equal(hex(fixed), "27640032ac56804c0149e6a807844235");
  assert.equal(hex(lowLatencySPS(fixed)), hex(fixed));
});

test("a web view with no live video decodes none", async () => {
  let decoders = 0;
  const body = [frame(1, [1, 0, 0, 0, 1, 0x67, 0x64, 0, 0x32]), null];
  const worker = { Uint8Array, DataView, TextDecoder, AbortController, performance, setTimeout: () => 0, clearTimeout,
    WorkerGlobalScope: function () {}, postMessage: () => {}, VideoDecoder: class { constructor() { decoders++; } configure() {} },
    fetch: async () => ({ ok: true, body: { getReader: () => ({ read: async () => {
      const next = body.shift();
      return next ? { done: false, value: new Uint8Array(next) } : { done: true };
    } }) } }) };
  worker.globalThis = worker;
  runInNewContext(readFileSync(new URL("../src/page_stream.js", import.meta.url), "utf8"), worker);
  worker.onmessage({ data: { open: "stream", video: true } });
  worker.onmessage({ data: { run: true } });
  await new Promise((done) => setTimeout(done, 20));
  assert.equal(body.length, 0, "the stream was read");
  assert.equal(decoders, 0);
});
