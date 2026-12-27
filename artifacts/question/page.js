  const $ = (id) => document.getElementById(id);
  let choice = null;
  let withOptions = false;
  function status(text, kind) { $("status").textContent = text; $("status").className = "status " + (kind || ""); }
  function refresh() { $("send").disabled = withOptions ? choice === null : !$("text").value.trim(); }
  async function load() {
    let question;
    try {
      const response = await fetch("data/question.json");
      if (!response.ok) throw new Error("data/question.json answered " + response.status);
      question = await response.json();
    } catch (e) {
      $("prompt").textContent = "This page draws a post holding question.json: " + e.message;
      return;
    }
    $("prompt").textContent = question.prompt || "";
    withOptions = Array.isArray(question.options) && question.options.length > 0;
    if (withOptions) {
      for (const option of question.options) {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = option;
        button.setAttribute("aria-pressed", "false");
        button.addEventListener("click", () => {
          choice = option;
          for (const b of $("options").children) b.setAttribute("aria-pressed", String(b === button));
          refresh();
        });
        $("options").append(button);
      }
      $("options").hidden = false;
      $("text").placeholder = "Note (optional)";
      $("text").setAttribute("aria-label", "Note");
    } else {
      $("text").placeholder = "Your answer";
    }
    $("text").hidden = false;
    $("text").addEventListener("input", refresh);
    refresh();
  }
  $("send").addEventListener("click", async () => {
    const value = {};
    const typed = $("text").value.trim();
    if (withOptions) {
      value.choice = choice;
      if (typed) value.note = typed;
    } else {
      value.text = typed;
    }
    $("send").disabled = true;
    try {
      await window.wheel.set("answer", value);
      status("Sent", "ok");
    } catch (e) {
      status(e.message, "bad");
      refresh();
    }
  });
  load();
