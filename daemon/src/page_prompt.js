// Wheel's prompt buttons for an artifact page: under every element with a `data-prompt` attribute
// (its value is the prompt) the page gets a Copy button and one "Open in <agent>" button for each
// agent whose program is found on the machine serving the page. Copy puts the prompt on the
// clipboard; an agent button opens a new chat pane to the right of this page's pane, started with
// the prompt as its first message. A page asks for it: <script src=".wheel/prompt.js"></script>.
// The row carries class `wheel-prompt`; its buttons are plain <button>s, so wheel.css styles them.
(() => {
  if (window.wheelPrompt) return;
  window.wheelPrompt = true;
  const base = location.pathname.replace(/^(\/artifacts\/[^/]+\/).*$/, "$1") + ".wheel/";

  const agents = fetch(base + "agents").then((response) => {
    if (!response.ok) throw new Error("agents: " + response.status);
    return response.json();
  });

  async function copy(text) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {} // a web view without the async clipboard falls back to the old route
    const area = document.createElement("textarea");
    area.value = text;
    area.style.cssText = "position:fixed;opacity:0";
    document.body.append(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    if (!ok) throw new Error("the clipboard refused the copy");
  }

  async function open(agent, prompt) {
    const response = await fetch(base + "agent", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ agent, prompt }),
    });
    if (!response.ok) throw new Error((await response.text()) || "agent: " + response.status);
  }

  // Run `action`, showing its outcome on the button for a moment.
  function press(button, label, action) {
    button.addEventListener("click", async () => {
      button.disabled = true;
      try {
        await action();
        button.textContent = "Done";
      } catch (error) {
        button.textContent = "Failed";
        button.title = String(error.message || error);
      }
      setTimeout(() => {
        button.textContent = label;
        button.title = "";
        button.disabled = false;
      }, 1500);
    });
  }

  const titled = (name) => name.charAt(0).toUpperCase() + name.slice(1);

  function addRow(element) {
    if (element.dataset.promptRow) return;
    element.dataset.promptRow = "1";
    const prompt = element.dataset.prompt;
    const row = document.createElement("div");
    row.className = "wheel-prompt";
    row.style.cssText = "display:flex;flex-wrap:wrap;gap:6px;margin-top:6px";
    const copyButton = document.createElement("button");
    copyButton.type = "button";
    copyButton.textContent = "Copy";
    press(copyButton, "Copy", () => copy(prompt));
    row.append(copyButton);
    element.after(row);
    agents.then(
      (list) => {
        for (const { name } of list) {
          const button = document.createElement("button");
          button.type = "button";
          const label = "Open in " + titled(name);
          button.textContent = label;
          press(button, label, () => open(name, prompt));
          row.append(button);
        }
      },
      () => {}, // no agent list: Copy still works
    );
  }

  const scan = (root) => {
    if (root.matches && root.matches("[data-prompt]")) addRow(root);
    root.querySelectorAll && root.querySelectorAll("[data-prompt]").forEach(addRow);
  };
  const start = () => {
    scan(document);
    new MutationObserver((changes) => {
      for (const change of changes) change.addedNodes.forEach((node) => node.nodeType === 1 && scan(node));
    }).observe(document.body, { childList: true, subtree: true });
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
