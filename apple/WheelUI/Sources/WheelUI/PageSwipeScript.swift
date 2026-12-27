/// Runs in every frame of a web view, in the app's own content world, and tells `PageSwipeHold`
/// whether the spot under the finger uses a sideways drag: `left` and `right` name the finger's
/// direction. It answers as the touch starts, and again after the first move, once the page's own
/// listeners have had their chance to call `preventDefault`. Every answer carries the age of the
/// touch it is about, so a late one is not taken for the next touch's. A frame cannot see the elements around
/// it, so it asks each frame above, cross-origin ones included, to answer for them too.
enum PageSwipeScript {
    static let handlerName = "wheelSwipe"

    static let script = """
    (() => {
      // When a touch started, on a clock every frame shares, and how long ago that is.
      const clock = stamp => performance.timeOrigin + stamp;
      const post = (at, answer) => window.webkit.messageHandlers.wheelSwipe.postMessage({ ...answer, age: clock(performance.now()) - at });
      // After every listener of the event being dispatched has run.
      const later = work => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => { channel.port1.close(); work(); };
        channel.port2.postMessage(0);
      };
      const uses = (path, y) => {
        let left = false, right = false;
        const root = document.documentElement;
        const rootStyle = root && getComputedStyle(root);
        const bodyIsViewport = rootStyle && rootStyle.overflowX === 'visible' && rootStyle.overflowY === 'visible';
        for (const element of path) {
          if (!(element instanceof Element)) continue;
          const style = getComputedStyle(element);
          const action = style.touchAction.split(' ');
          if (!['auto', 'manipulation', 'pan-x'].some(a => action.includes(a))) {
            if (!action.includes('pan-right')) left = true;
            if (!action.includes('pan-left')) right = true;
          }
          // The viewport's own panning is the web view's scroll view, which the app reads itself.
          if (element !== root && !(element === document.body && bodyIsViewport)
              && (style.overflowX === 'auto' || style.overflowX === 'scroll')) {
            const most = element.scrollWidth - element.clientWidth;
            if (most > 1) {
              const at = style.direction === 'rtl' ? element.scrollLeft + most : element.scrollLeft;
              if (at < most - 1) left = true;
              if (at > 1) right = true;
            }
          }
          const range = element instanceof HTMLInputElement && element.type === 'range' && !element.disabled;
          // A media element's scrubber runs along its bottom edge, out of reach of the page.
          const scrubber = element instanceof HTMLMediaElement && element.controls
            && y > element.getBoundingClientRect().bottom - 60;
          if (range || scrubber) left = right = true;
        }
        return { left, right };
      };
      // A selection's handles sit at its two ends, and are no element of the page.
      const onHandle = touch => {
        const selection = getSelection();
        if (!selection || selection.isCollapsed || !selection.rangeCount) return false;
        const rects = selection.getRangeAt(0).getClientRects();
        const near = (rect, x) => rect && Math.abs(touch.clientX - x) < 30
          && touch.clientY > rect.top - 30 && touch.clientY < rect.bottom + 30;
        const first = rects[0], last = rects[rects.length - 1];
        return near(first, first && first.left) || near(last, last && last.right);
      };
      let depth = 0;
      for (let frame = window; frame !== frame.parent; frame = frame.parent) depth++;
      const ask = at => window.parent.postMessage({ wheelSwipe: at }, '*');
      window.addEventListener('message', event => {
        const at = event.data && event.data.wheelSwipe;
        if (typeof at !== 'number') return;
        // Ours alone: the page's own listeners never see it.
        event.stopImmediatePropagation();
        let element = Array.from(document.querySelectorAll('iframe, frame')).find(f => f.contentWindow === event.source);
        const path = [];
        while (element) {
          path.push(element);
          element = element.assignedSlot || element.parentElement || element.getRootNode().host;
        }
        post(at, { phase: 'frame', ...uses(path, 0) });
        if (depth) ask(at);
      }, true);
      let moved = false;
      let started = 0;
      const options = { capture: true, passive: true };
      window.addEventListener('touchstart', event => {
        moved = false;
        const at = started = clock(event.timeStamp);
        const answer = uses(event.composedPath(), event.touches[0].clientY);
        if (onHandle(event.touches[0])) answer.left = answer.right = true;
        if (depth) ask(at);
        later(() => post(at, { phase: 'start', depth, ...answer, prevented: event.defaultPrevented }));
      }, options);
      window.addEventListener('touchmove', event => {
        if (moved) return;
        moved = true;
        const at = started;
        later(() => post(at, { phase: 'move', prevented: event.defaultPrevented }));
      }, options);
    })();
    """
}
