// Wheel's player for a plugin backend's live stream: <script src=".wheel/stream.js"></script> (ADR-0053).
//
//   const stream = wheelStream("stream", { video, volume, onState })
//     url      the backend's never-ending response, relative to the page
//     video    the <video> that shows the picture; leave it out for sound alone
//     volume   0 to 1; also `stream.volume = x`
//     onData   (value): each data frame
//     onState  (state, why): "connecting", "live" (a frame or sound arrived), "waiting" (dropped; it retries)
//   stream.stats()  -> Promise of { video, time, width, height, audio }: frames shown, the last
//                      frame's time in microseconds, when it was decoded (ms since 1970), its
//                      size, audio packets played
//   stream.close()
//   const send = wheelStream.sender("input")   send(event, key?) posts events in order, as a JSON
//                      array; an event replaces the one queued before it under the same `key`
//
// The stream is frames of a type byte, a 4-byte big-endian length and a payload:
//   1  parameter sets: a codec byte (1 H.264, 2 HEVC), then the sets in Annex-B
//   2  video: an 8-byte time in microseconds, then one access unit in Annex-B
//   3  audio: a 4-byte sample rate, a channel count byte, interleaved s16 little-endian PCM
//   4  the end: why the backend ended the stream, as text
//   5  data: JSON for the page, handed to `onData`, in step with the picture and the sound
//
// A worker reads and decodes it and feeds the <video> through a VideoTrackGenerator; an audio
// worklet plays the sound. It stops while the page cannot be seen and starts again when it can.
(() => {
  // The one Accept value a Wheel client hands over as it arrives, besides an event stream's.
  const ACCEPT = "application/vnd.wheel.stream";

  class Reader {
    constructor(on) {
      this.on = on;
      this.parts = [];
      this.size = 0;
      this.need = 5;
    }
    push(chunk) {
      this.parts.push(chunk);
      this.size += chunk.length;
      if (this.size < this.need) return;
      let all = this.parts[0];
      if (this.parts.length > 1) {
        all = new Uint8Array(this.size);
        let o = 0;
        for (const p of this.parts) {
          all.set(p, o);
          o += p.length;
        }
      }
      const view = new DataView(all.buffer, all.byteOffset, all.byteLength);
      let at = 0;
      this.need = 5;
      while (all.length - at >= 5) {
        const n = view.getUint32(at + 1);
        if (all.length - at - 5 < n) {
          this.need = 5 + n;
          break;
        }
        this.on(all[at], all.subarray(at + 5, at + 5 + n));
        at += 5 + n;
      }
      const rest = all.slice(at);
      this.parts = rest.length ? [rest] : [];
      this.size = rest.length;
    }
  }

  // The NAL units of an Annex-B byte string.
  function units(b) {
    const s = [];
    for (let i = 0; i + 2 < b.length; i++) {
      if (b[i] === 0 && b[i + 1] === 0 && b[i + 2] === 1) {
        s.push(i + 3);
        i += 2;
      }
    }
    return s.map((a, k) => {
      let e = k + 1 < s.length ? s[k + 1] - 3 : b.length;
      while (k + 1 < s.length && e > a && b[e - 1] === 0) e--;
      return b.subarray(a, e);
    });
  }

  function annexb(list) {
    const out = new Uint8Array(list.reduce((n, u) => n + 4 + u.length, 0));
    let o = 0;
    for (const u of list) {
      out[o + 3] = 1;
      out.set(u, o + 4);
      o += 4 + u.length;
    }
    return out;
  }

  // WebKit holds frames back until it knows none comes out of order. An H.264 SPS says so in its
  // VUI's bitstream_restriction (max_num_reorder_frames 0); hardware encoders often leave it out.
  // This writes it in: a live stream is sent with none.
  function lowLatencySPS(nal) {
    const src = [];
    for (let i = 0; i < nal.length; i++) {
      if (i > 1 && nal[i] === 3 && nal[i - 1] === 0 && nal[i - 2] === 0) continue;
      src.push(nal[i]);
    }
    let at = 0;
    const bit = () => (src[at >> 3] >> (7 - (at++ & 7))) & 1;
    const u = (n) => {
      let v = 0;
      while (n--) v = v * 2 + bit();
      return v;
    };
    const ue = () => {
      let z = 0;
      while (!bit()) if (++z > 32) throw new Error("bad SPS");
      return 2 ** z - 1 + u(z);
    };
    at = 8;
    const profile = u(8);
    u(16);
    ue();
    if ([100, 110, 122, 244, 44, 83, 86, 118, 128].includes(profile)) {
      const chroma = ue();
      if (chroma === 3) bit();
      ue();
      ue();
      bit();
      if (bit()) {
        for (let i = 0; i < (chroma === 3 ? 12 : 8); i++) {
          if (!bit()) continue;
          let last = 8;
          let next = 8;
          for (let j = 0; j < (i < 6 ? 16 : 64); j++) {
            if (next) {
              const v = ue();
              next = (last + (v & 1 ? (v + 1) / 2 : -v / 2) + 256) % 256;
            }
            last = next || last;
          }
        }
      }
    }
    ue();
    const order = ue();
    if (order === 0) ue();
    else if (order === 1) {
      bit();
      ue();
      ue();
      for (let i = ue(); i > 0; i--) ue();
    }
    const refs = ue();
    bit();
    ue();
    ue();
    if (!bit()) bit();
    bit();
    if (bit()) {
      ue();
      ue();
      ue();
      ue();
    }
    const vuiAt = at;
    const vui = bit();
    let end = vuiAt;
    if (vui) {
      if (bit() && u(8) === 255) u(32);
      if (bit()) bit();
      if (bit()) {
        u(4);
        if (bit()) u(24);
      }
      if (bit()) {
        ue();
        ue();
      }
      if (bit()) {
        u(32);
        u(32);
        bit();
      }
      const hrd = () => {
        const n = ue() + 1;
        u(8);
        for (let i = 0; i < n; i++) {
          ue();
          ue();
          bit();
        }
        u(20);
      };
      const a = bit();
      if (a) hrd();
      const b = bit();
      if (b) hrd();
      if (a || b) bit();
      bit();
      end = at;
      // A restriction that already allows no reordering is left alone.
      if (bit()) {
        bit();
        ue();
        ue();
        ue();
        ue();
        if (ue() === 0) return nal;
      }
    }
    const out = [];
    const copy = (from, to) => {
      for (let i = from; i < to; i++) out.push((src[i >> 3] >> (7 - (i & 7))) & 1);
    };
    copy(0, vuiAt);
    out.push(1);
    if (vui) copy(vuiAt + 1, end);
    else out.push(0, 0, 0, 0, 0, 0, 0, 0);
    const put = (v) => {
      const b = (v + 1).toString(2);
      for (let i = 1; i < b.length; i++) out.push(0);
      for (const c of b) out.push(Number(c));
    };
    out.push(1, 1);
    put(0);
    put(0);
    put(16);
    put(16);
    put(0);
    put(Math.max(refs, 1));
    out.push(1);
    while (out.length & 7) out.push(0);
    const bytes = [];
    let zeros = 0;
    for (let i = 0; i < out.length; i += 8) {
      let v = 0;
      for (let j = 0; j < 8; j++) v = v * 2 + out[i + j];
      if (zeros >= 2 && v <= 3) {
        bytes.push(3);
        zeros = 0;
      }
      bytes.push(v);
      zeros = v ? 0 : zeros + 1;
    }
    return new Uint8Array(bytes);
  }

  const nalType = (codec, u) => (codec === 1 ? u[0] & 31 : (u[0] >> 1) & 63);
  const isSet = (codec, t) => (codec === 1 ? t === 7 || t === 8 : t >= 32 && t <= 34);
  const isKey = (codec, t) => (codec === 1 ? t === 5 : t >= 16 && t <= 21);
  const hex = (x) => x.toString(16).padStart(2, "0");

  // ---- the audio worklet: interleaved s16 in, at most 250 ms waiting, the oldest dropped
  function worklet() {
    registerProcessor(
      "wheel-stream",
      class extends AudioWorkletProcessor {
        constructor(options) {
          super();
          this.channels = options.processorOptions.channels;
          this.queue = [];
          this.at = 0;
          this.frames = 0;
          this.port.onmessage = (e) => {
            e.data.port.onmessage = (m) => this.take(new Int16Array(m.data));
          };
        }
        take(pcm) {
          this.queue.push(pcm);
          this.frames += pcm.length / this.channels;
          while (this.frames > sampleRate / 4 && this.queue.length > 1) {
            this.frames -= this.queue.shift().length / this.channels - this.at;
            this.at = 0;
          }
        }
        process(_, [out]) {
          for (let i = 0; i < out[0].length; i++) {
            const pcm = this.queue[0];
            if (!pcm) break;
            for (let c = 0; c < out.length; c++) out[c][i] = pcm[this.at * this.channels + Math.min(c, this.channels - 1)] / 32768;
            this.at++;
            this.frames--;
            if (this.at * this.channels >= pcm.length) {
              this.queue.shift();
              this.at = 0;
            }
          }
          return true;
        }
      },
    );
  }

  // ---- the worker: fetch, split, decode
  function worker() {
    let url, wantsVideo, writer, abort, decoder, params, codec, sound, soundAsked, live, retry;
    let wait = 500;
    let ended;
    let run = 0;
    const stats = { video: 0, time: 0, at: 0, width: 0, height: 0, audio: 0 };
    const state = (name, why) => postMessage({ state: name, why });
    const heard = () => {
      wait = 500;
      if (!live) state("live");
      live = true;
    };

    function drop() {
      if (decoder && decoder.state !== "closed") decoder.close();
      decoder = undefined;
    }

    function configure(payload) {
      const id = payload[0];
      const sets = units(payload.subarray(1)).map((u) => (id === 1 && nalType(1, u) === 7 ? lowLatencySPS(u) : u.slice()));
      const sps = sets.find((u) => nalType(id, u) === 7);
      if (id === 1 && !sps) return;
      const joined = annexb(sets);
      // A backend that repeats its sets keeps its decoder: a new one drops frames until a keyframe.
      if (decoder?.state === "configured" && id === codec && String(joined) === String(params)) return;
      const next = id === 1 ? "avc1." + hex(sps[1]) + hex(sps[2]) + hex(sps[3]) : "hev1.1.6.L153.B0";
      drop();
      codec = id;
      params = joined;
      decoder = new VideoDecoder({
        output: (frame) => {
          stats.video++;
          stats.time = frame.timestamp;
          stats.at = performance.timeOrigin + performance.now();
          stats.width = frame.displayWidth;
          stats.height = frame.displayHeight;
          heard();
          writer.write(frame).catch(() => {});
        },
        error: (e) => restart("the video could not be decoded: " + e.message),
      });
      decoder.configure({ codec: next, optimizeForLatency: true });
      decoder.keyed = false;
    }

    function frame(type, p) {
      if (type === 4) {
        ended = new TextDecoder().decode(p);
        return;
      }
      if (type === 5) {
        heard();
        return postMessage({ data: JSON.parse(new TextDecoder().decode(p)) });
      }
      if (type === 1 && wantsVideo) return configure(p);
      if (type === 2 && decoder) {
        const view = new DataView(p.buffer, p.byteOffset);
        const time = view.getUint32(0) * 4294967296 + view.getUint32(4);
        const all = units(p.subarray(8)).filter((u) => !isSet(codec, nalType(codec, u)));
        const key = all.some((u) => isKey(codec, nalType(codec, u)));
        if (!key && !decoder.keyed) return;
        decoder.keyed = true;
        let data = annexb(all);
        if (key) {
          const both = new Uint8Array(params.length + data.length);
          both.set(params);
          both.set(data, params.length);
          data = both;
        }
        decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: time, data }));
      }
      if (type === 3) {
        const view = new DataView(p.buffer, p.byteOffset);
        if (!sound) {
          if (!soundAsked) {
            soundAsked = true;
            postMessage({ audio: { rate: view.getUint32(0), channels: p[4] } });
          }
          return;
        }
        const pcm = p.slice(5);
        stats.audio++;
        heard();
        sound.postMessage(pcm.buffer, [pcm.buffer]);
      }
    }

    async function read() {
      const mine = ++run;
      abort = new AbortController();
      live = false;
      state("connecting");
      let why = "the stream ended";
      ended = undefined;
      try {
        const response = await fetch(url, { headers: { Accept: ACCEPT }, cache: "no-store", signal: abort.signal });
        if (!response.ok) {
          const body = await response.json().catch(() => ({}));
          throw new Error(body.error || "the backend answered " + response.status);
        }
        const reader = new Reader(frame);
        const body = response.body.getReader();
        for (;;) {
          const { done, value } = await body.read();
          if (done || mine !== run) break;
          reader.push(value);
        }
      } catch (e) {
        why = e.message;
      }
      if (mine === run) restart(ended || why);
    }

    function stop() {
      run++;
      clearTimeout(retry);
      abort?.abort();
      drop();
    }

    function restart(why) {
      stop();
      state("waiting", why);
      retry = setTimeout(read, wait);
      wait = Math.min(wait * 2, 5000);
    }

    onmessage = ({ data }) => {
      if (data.open) {
        url = data.open;
        wantsVideo = data.video;
        if (wantsVideo) {
          if (typeof VideoTrackGenerator === "undefined") return state("waiting", "this web view cannot show live video");
          const generator = new VideoTrackGenerator();
          writer = generator.writable.getWriter();
          postMessage({ track: generator.track }, [generator.track]);
        }
      } else if (data.sound) sound = data.sound;
      else if (data.run === true) read();
      else if (data.run === false) stop();
      else if (data.stats) postMessage({ stats });
    };
  }

  // ---- the page
  function page() {
    const script = document.currentScript.src;

    function wheelStream(url, { video, volume = 1, onState, onData } = {}) {
      const decode = new Worker(script);
      let context, gain, running = false, closed = false, onScreen = true;
      const asked = [];
      if (video) {
        video.muted = true;
        video.autoplay = true;
        video.playsInline = true;
      }
      const audio = async ({ rate, channels }) => {
        if (context) return;
        context = new AudioContext({ sampleRate: rate, latencyHint: "interactive" });
        await context.audioWorklet.addModule(script);
        const node = new AudioWorkletNode(context, "wheel-stream", { outputChannelCount: [2], processorOptions: { channels } });
        gain = context.createGain();
        gain.gain.value = volume;
        node.connect(gain).connect(context.destination);
        const link = new MessageChannel();
        node.port.postMessage({ port: link.port1 }, [link.port1]);
        decode.postMessage({ sound: link.port2 }, [link.port2]);
        if (running) context.resume();
      };
      decode.onmessage = ({ data }) => {
        if (data.stats) return asked.splice(0).forEach((done) => done({ ...data.stats, sound: context?.state }));
        if (data.track) {
          video.srcObject = new MediaStream([data.track]);
          video.play().catch(() => {});
        } else if ("data" in data) onData?.(data.data);
        else if (data.audio) audio(data.audio).catch((e) => onState?.("waiting", "the sound could not start: " + e.message));
        else if (data.state) onState?.(data.state, data.why);
      };
      decode.onerror = (e) => onState?.("waiting", e.message);
      // A web view that would not start sound on its own starts it at the first press.
      const unlock = () => running && context?.state === "suspended" && context.resume();
      const sync = () => {
        const run = !closed && onScreen && document.visibilityState === "visible";
        if (run === running) return;
        running = run;
        decode.postMessage({ run });
        if (run) {
          context?.resume();
          video?.play().catch(() => {});
        } else context?.suspend();
      };
      const watch = new IntersectionObserver((entries) => {
        onScreen = entries.some((e) => e.isIntersecting);
        sync();
      });
      watch.observe(video || document.documentElement);
      document.addEventListener("visibilitychange", sync);
      document.addEventListener("pointerdown", unlock, true);
      document.addEventListener("keydown", unlock, true);
      decode.postMessage({ open: new URL(url, location.href).href, video: Boolean(video) });
      sync();
      return {
        set volume(v) {
          volume = v;
          if (gain) gain.gain.value = v;
        },
        get volume() {
          return volume;
        },
        stats: () => new Promise((done) => {
          asked.push(done);
          decode.postMessage({ stats: true });
        }),
        close() {
          closed = true;
          sync();
          watch.disconnect();
          document.removeEventListener("visibilitychange", sync);
          document.removeEventListener("pointerdown", unlock, true);
          document.removeEventListener("keydown", unlock, true);
          context?.close();
          decode.terminate();
        },
      };
    }

    wheelStream.sender = (url, failed) => {
      let queue = [];
      let busy = false;
      const flush = async () => {
        busy = true;
        while (queue.length) {
          const batch = queue.splice(0).map((q) => q.event);
          try {
            const response = await fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(batch) });
            if (!response.ok) throw new Error("the backend answered " + response.status);
          } catch (e) {
            failed?.(e.message);
          }
        }
        busy = false;
      };
      return (event, key) => {
        if (key && queue.length && queue[queue.length - 1].key === key) queue.pop();
        queue.push({ event, key });
        if (!busy) flush();
      };
    };

    window.wheelStream = wheelStream;
  }

  if (typeof registerProcessor === "function") worklet();
  else if (typeof document !== "undefined") page();
  else if (typeof WorkerGlobalScope !== "undefined") worker();
  else globalThis.wheelStreamParts = { Reader, units, annexb, lowLatencySPS };
})();
