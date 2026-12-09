// Exercise the bundled scene's existing controls after its entrance sequence.
const lesson = new URLSearchParams(location.search).get("teach");
if (["walk", "sit", "roll"].includes(lesson)) {
  const until = performance.now() + 90000;
  const sendKey = (type, code) => window.dispatchEvent(new KeyboardEvent(type, {code, bubbles: true}));
  const timer = setInterval(() => {
    const sim = window.rl;
    if (!sim || sim.inputLocked || sim.respawnActive || sim.mode !== "walk") {
      if (performance.now() > until) {
        clearInterval(timer);
        const feedback = document.createElement("p");
        feedback.textContent = document.documentElement.lang.startsWith("zh") ? "预览暂未就绪" : "Preview did not become ready";
        feedback.setAttribute("role", "alert");
        feedback.style.cssText = "position:fixed;top:0;left:0;background:#222;color:white;padding:8px;z-index:999";
        document.body.append(feedback);
      }
      return;
    }
    clearInterval(timer);
    if (lesson === "roll") {
      sim.triggerRoll();
    } else if (lesson === "sit") {
      sendKey("keydown", "KeyR");
      sendKey("keyup", "KeyR");
      setTimeout(() => { sendKey("keydown", "KeyR"); sendKey("keyup", "KeyR"); }, 2300);
    } else {
      sendKey("keydown", "ArrowUp");
      setTimeout(() => sendKey("keyup", "ArrowUp"), 1600);
    }
  }, 100);
}
