// Exercise the actual bundled MuJoCo scene and inspect the same results as Studio.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const assert = require("node:assert/strict"),
  fs = require("node:fs/promises"),
  path = require("node:path"),
  http = require("node:http");
async function run() {
  const root = path.resolve(__dirname, "../ui/dist/official-simulator");
  const mime = {
    ".mjs": "text/javascript",
    ".js": "text/javascript",
    ".html": "text/html",
    ".css": "text/css",
    ".wasm": "application/wasm",
  };
  const server = http.createServer(async (req, res) => {
    const file = new URL(req.url, "http://localhost").pathname;
    try {
      res.setHeader(
        "Content-Type",
        mime[path.extname(file)] ?? "application/octet-stream",
      );
      res.end(await fs.readFile(path.join(root, file)));
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  let browser;
  try {
    browser = await chromium.launch({
      executablePath: process.env.CHROME_EXECUTABLE,
      args: ["--enable-unsafe-swiftshader"],
    });
    const page = await browser.newPage();
    await page.addInitScript(() => {
      window.__TAURI__ = {
        core: {
          invoke: async (command, args) => {
            if (command === "gpu_catalog")
              return { tasks: [], gpus: ["fixture-gpu"] };
            if (command === "gpu_save_demonstration") {
              window.trainingInput = args.recording;
              return { id: "fixture-digest" };
            }
            if (command === "gpu_submit") {
              window.spec = args.spec;
              return { id: "fixture-job" };
            }
            throw new Error("Unexpected command " + command);
          },
        },
      };
    });
    const task = process.env.STUDIO_BEHAVIOR || "walk";
    const url =
      "http://127.0.0.1:" +
      server.address().port +
      "/index.html?boot=1&lang=en&lab=" +
      task;
    // A failed bundled policy should report the engine error without waiting for a timeout.
    const policyRoute = "**/policies/BEST_alpha_walking.onnx*";
    await page.route(policyRoute, route => route.fulfill({status:503, body:"fixture failure"}));
    await page.goto(url);
    const retry = page.getByRole("button", { name: "Retry simulator" });
    await retry.waitFor({timeout:15000});
    assert.match(await page.locator("#status").innerText(), /503|BEST_alpha_walking/i);
    await page.unroute(policyRoute);
    let releasePolicy, observeRequest;
    const hold = new Promise(resolve => { releasePolicy = resolve; });
    const requested = new Promise(resolve => { observeRequest = resolve; });
    await page.route(policyRoute, async route => {
      observeRequest();
      await hold;
      await route.continue();
    });
    await page.clock.install();
    await retry.click();
    await requested;
    await page.locator("#status").filter({hasText:"Loading the official simulator"}).waitFor();
    await page.clock.fastForward(91000);
    await page.locator("#status").filter({hasText:"Wait or retry"}).waitFor();
    assert.ok(await retry.isVisible());
    releasePolicy();
    const start = page.getByRole("button", { name: "Run paired tests" });
    await page.waitForFunction(
      () =>
        window.rl?.lab &&
        !document
          .querySelector('.laboratory-tools')
          ?.shadowRoot.querySelector("#fields").disabled,
      null,
      { timeout: 90000 },
    );
    assert.equal(await start.evaluate(el => getComputedStyle(el).backgroundColor), "rgb(255, 122, 47)");
    const scene = page.locator("#root canvas").first();
    const controls = page.locator("aside").last();
    const canvasBox = await scene.boundingBox(), controlsBox = await controls.boundingBox();
    assert.ok(canvasBox.x + canvasBox.width <= controlsBox.x + 1, "controls have their own column beside the canvas");
    await page.setViewportSize({width: 600, height: 720});
    await page.waitForFunction(() => {
      const canvas = document.querySelector("#root canvas").getBoundingClientRect();
      const tools = document.querySelector(".laboratory-tools").getBoundingClientRect();
      return canvas.bottom <= tools.top + 1;
    });
    const narrowScene = await scene.boundingBox(), narrowControls = await controls.boundingBox();
    assert.ok(narrowScene.y + narrowScene.height <= narrowControls.y + 1, "narrow windows stack the controls beneath the scene");
    await page.setViewportSize({width: 1280, height: 800});
    if (await page.getByLabel("Starting policy").isVisible()) {
      const startingPolicy = page.getByLabel("Starting policy");
      await startingPolicy.click();
      const menu = page.getByRole("listbox", {name:"Starting policy"});
      const box = await menu.boundingBox();
      assert.ok(box && box.y >= 0 && box.y + box.height <= page.viewportSize().height, "lower choices stay within the panel");
      await menu.getByRole("option", {name:"Learn from demonstrations only"}).click();
      assert.equal(await startingPolicy.inputValue(), "scratch");
      await startingPolicy.press("Enter");
      await page.keyboard.press("Home");
      await page.keyboard.press("Enter");
      assert.equal(await startingPolicy.inputValue(), "official");
    }
    const results = await page.evaluate(async (task) => {
      const { trial } = await import("./trials.mjs");
      const one = await trial(window.rl, task, 37),
        two = await trial(window.rl, task, 37);
      return {
        repeat: JSON.stringify(one.poses) === JSON.stringify(two.poses),
        passed: one.passed,
        visible: !window.rl.inputLocked && !window.rl.respawnActive,
      };
    }, task);
    assert.equal(
      results.visible,
      true,
      "replay view stays visible across resets",
    );
    assert.equal(
      results.repeat,
      true,
      "identical seeds and weights reproduce each physics tick",
    );
    if (process.env.STUDIO_CANDIDATE) {
      await page.locator("#model").setInputFiles(process.env.STUDIO_CANDIDATE);
      await page.locator("#models").filter({ hasText: path.basename(process.env.STUDIO_CANDIDATE) }).waitFor();
    }
    await start.click();
    await page.getByText(/Tests saved/).waitFor({ timeout: 90000 });
    const report = await page.locator("#results").innerText();
    assert.match(report, /Baseline · \d\/3/);
    if (process.env.STUDIO_CANDIDATE) assert.match(report, /Candidate · \d\/3/);
    console.log(task, report);
    await page
      .getByRole("button", { name: "Replay", exact: true })
      .first()
      .click();
    await page.getByRole("button", { name: "Stop", exact: true }).click();
    if (!process.env.STUDIO_CANDIDATE) {
      await page.reload();
      await page.getByText(/Baseline · \d\/3/).waitFor({ timeout: 90000 });
      if (task === "walk") {
        await page.getByRole("button", { name: "Record my driving" }).click();
        await page.keyboard.down("ArrowUp");
        await page.waitForTimeout(1200);
        await page.keyboard.up("ArrowUp");
        await page.getByRole("button", { name: "Stop", exact: true }).click();
        await page.getByText("Driving episode saved").waitFor();
        await page.reload();
        await page
          .getByText(/Saved episodes · 1\/16/)
          .waitFor({ timeout: 90000 });
        await page
          .getByRole("button", { name: "Record reference demonstration" })
          .click();
        await page
          .getByText(/Saved episodes · 2\/16/)
          .waitFor({ timeout: 90000 });
        assert.equal(
          await page.evaluate(() => window.trainingInput),
          undefined,
        );
        await page
          .getByRole("button", { name: "Submit paid GPU imitation training" })
          .click();
        await page.getByText(/fixture-job/).waitFor();
        const summary = await page.evaluate(() => {
          const { references, episodes } = window.trainingInput;
          return {
            bytes: atob(references.walk).length,
            seeds: episodes.map((e) => e.seed),
            spec: window.spec,
          };
        });
        assert.ok(summary.bytes > 700000);
        assert.equal(new Set(summary.seeds).size, 2);
        assert.equal(summary.spec.task, "Studio-ImitateWalk-Alpha-v1");
        assert.equal(summary.spec.environments, 1);
        await page
          .getByRole("button", { name: "Remove episode" })
          .first()
          .click();
        await page.getByText(/Saved episodes · 1\/16/).waitFor();
      }
    }
  } finally {
    await browser?.close();
    server.close();
  }
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
