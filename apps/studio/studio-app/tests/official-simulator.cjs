// Run against the bundled scene after a Trunk build.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const assert = require("node:assert/strict");

async function run() {
  const root = path.resolve(__dirname, "../ui/dist/official-simulator");
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm" };
  const server = createServer(async (req, res) => {
    const file = new URL(req.url, "http://localhost").pathname;
    try {
      const data = await readFile(path.join(root, file));
      res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" }).end(data);
    } catch { res.writeHead(404).end(); }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  let browser;
  try {
    browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE, args: ["--enable-unsafe-swiftshader"] });
    const page = await browser.newPage();
    const base = "http://127.0.0.1:" + server.address().port + "/index.html?boot=1";
    await page.addInitScript(() => {
      window.__TAURI__ = {core:{invoke:async () => [
        {id:"training-run", name:"cloud-policy", kind:"onnx", task:"Mjlab-Velocity-Flat-MicroDuck"}
      ]}};
    });
    await page.goto(base + "&model=training-run");
    await page.getByRole("option", {name:"cloud-policy"}).waitFor({state:"attached"});
    assert.equal(await page.getByLabel("动作类型").inputValue(), "walk");
    const moves = page.locator(".studio-moves");
    assert.equal(await moves.evaluate(el => getComputedStyle(el).borderTopLeftRadius), "0px");
    assert.equal(await page.evaluate(async () => (await document.fonts.load("16px Anton")).length), 1);
    await page.goto(base);
    await page.waitForFunction(() => window.rl?.sessions.walk && !window.rl.inputLocked, null, { timeout: 90000 });
    await page.getByText("Sit / Stand", {exact:true}).waitFor();
    await page.getByText(/drag to orbit.*scroll to zoom/i).waitFor();
    await page.locator("summary").filter({ hasText: "本地动作" }).click();
    await page.getByRole("button", { name: "本地文件" }).click();
    await page.locator("input[type=file]").setInputFiles(path.join(root, "policies/roulade.onnx"));
    await page.getByRole("button", { name: "加载动作" }).click();
    await page.waitForFunction(() => window.rl.customPolicy?.slot === "trick");
    await page.getByText("Start / Finish", {exact:true}).waitFor();
    await page.locator("canvas").first().click({position:{x:12,y:100},force:true});
    await page.keyboard.press("r");
    await page.waitForFunction(() => window.rl.mode === "roll");
    await page.waitForFunction(() => window.rl.mode === "walk", null, { timeout: 90000 });
    await page.getByRole("button", { name: "恢复官方动作" }).click();
    assert.equal(await page.evaluate(() => window.rl.customPolicy), null);
    for (const lesson of ["walk", "roll", "sit"]) {
      await page.goto(base + "&teach=" + lesson);
      await page.waitForFunction((lesson) => {
        const rl = window.rl;
        if (!rl || rl.customPolicy) return false;
        if (lesson === "walk") return rl.kbSource.command[0] > 0;
        if (lesson === "sit") return rl.sitFlag === 1 && rl.mode === "sitstand";
        return rl.mode === "roll";
      }, lesson, {timeout:90000});
      await page.waitForFunction(() => window.rl.mode === "walk" && window.rl.kbSource.command[0] === 0 && !window.rl.sitFlag, null, {timeout:90000});
    }
    console.log("Three teaching previews ran the built-in policies and returned to walking mode.");
    console.log("Official scene loaded roulade, executed R, returned to walk and restored its default policy.");
  } finally {
    if (browser) await browser.close();
    server.close();
  }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
