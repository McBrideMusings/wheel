import Foundation

/// How a page says whether what it sends to the speakers is silence. WebKit's `_isPlayingAudio` is true for any
/// running AudioWorklet, silent ones included, so a page it names is marked only when this script does not call it
/// quiet. The Mac's GPUI client reads this same script out of this file.
public enum PageSoundScript {
    /// The message handler the script posts to.
    public static let handlerName = "wheelSound"

    /// Runs in every frame at document start. Posts `{frame, state}`, `state` being `loud`, `quiet` (web audio
    /// running and sending silence) or `none`, when it changes; the main frame's `new` drops the last page's reports.
    /// An analyser beside each connection to the speakers reads the level; nothing sits in the page's audio path.
    public static let script = #"""
    (() => {
      const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wheelSound;
      if (!handler || !window.AudioNode) return;
      const frame = Math.random().toString(36).slice(2);
      const taps = new Map();
      const media = new Set();
      let sent = 'none', loudAt = -Infinity, timer = 0;
      const post = state => { if (state !== sent) { sent = state; handler.postMessage({ frame, state }); } };
      const check = () => {
        let web = false, loud = false;
        for (const [context, tap] of taps) {
          if (context.state === 'closed') { taps.delete(context); continue; }
          web = true;
          if (context.state !== 'running') continue;
          tap.analyser.getFloatTimeDomainData(tap.samples);
          if (tap.samples.some(s => Math.abs(s) > 1e-5)) loud = true;
        }
        for (const m of media) {
          // A finished player is let go; playing it again brings it back.
          if (m.paused || m.ended) media.delete(m);
          else if (!m.muted && m.volume > 0) loud = true;
        }
        if (loud) loudAt = performance.now();
        // A second's hold, so the gap between two notes does not blink the mark.
        post(performance.now() - loudAt < 1000 ? 'loud' : web ? 'quiet' : 'none');
        if (sent === 'none' && !taps.size && !media.size) { clearInterval(timer); timer = 0; }
      };
      const watch = () => { timer = timer || setInterval(check, 500); };
      const connect = AudioNode.prototype.connect, disconnect = AudioNode.prototype.disconnect;
      AudioNode.prototype.connect = function (to, ...rest) {
        const result = connect.call(this, to, ...rest);
        if (to instanceof AudioDestinationNode && !(window.OfflineAudioContext && to.context instanceof OfflineAudioContext)) {
          try {
            let tap = taps.get(to.context);
            if (!tap) {
              const analyser = to.context.createAnalyser();
              analyser.fftSize = 32768;
              taps.set(to.context, tap = { analyser, samples: new Float32Array(analyser.fftSize) });
            }
            connect.call(this, tap.analyser, rest[0] || 0);
            if (sent === 'none') post('quiet');
            watch();
          } catch (e) { console.warn('wheel: cannot read this audio level', e); }
        }
        return result;
      };
      AudioNode.prototype.disconnect = function (...args) {
        const result = disconnect.apply(this, args);
        const tap = taps.get(this.context);
        if (tap && args[0] instanceof AudioDestinationNode) { try { disconnect.call(this, tap.analyser); } catch (e) {} }
        return result;
      };
      const heard = m => { media.add(m); watch(); };
      const play = HTMLMediaElement.prototype.play;
      HTMLMediaElement.prototype.play = function (...args) { heard(this); return play.apply(this, args); };
      addEventListener('play', e => { if (e.target instanceof HTMLMediaElement) heard(e.target); }, true);
      addEventListener('pagehide', () => post('none'));
      addEventListener('pageshow', e => { if (e.persisted) { sent = 'none'; check(); } });
      if (window === top) handler.postMessage({ frame, state: 'new' });
    })();
    """#
}
