// Exercise the packaged UI in each language and theme. The simulator has its own integration test.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

async function run() {
  const dist = path.resolve(__dirname, "../ui/dist");
  const browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE });
  try {
    for (const theme of ["dark", "light"]) {
      for (const language of ["zh", "en"]) {
        const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, reducedMotion: "reduce" });
        await page.route("http://studio.test/**", async route => {
          const file = new URL(route.request().url()).pathname.slice(1) || "index.html";
          if (file.startsWith("official-simulator/")) return route.fulfill({ body: "" });
          await route.fulfill({ path: path.join(dist, file) });
        });
        await page.addInitScript(() => {
          window.__TAURI__ = { event: { listen: async () => () => {} }, core: { invoke: async () => null } };
        });
        const capture = async name => {
          if (!process.env.STUDIO_SCREENSHOTS) return;
          const file = path.join(process.env.STUDIO_SCREENSHOTS, [language,theme,name].join("-") + ".png");
          await page.screenshot({ path: file, animations: "disabled" });
        };
        await page.goto("http://studio.test/");
        if (theme === "light") await page.locator(".product-top .chip").last().click();
        if (language === "en") await page.locator(".product-top .chip").first().click();
        const css = (locator, key) => locator.evaluate((el, k) => getComputedStyle(el)[k], key);
        assert.equal(await css(page.locator(".product-card"), "borderTopLeftRadius"), "0px");
        await page.evaluate(() => document.fonts.ready);
        assert.equal(await page.evaluate(() => document.fonts.check("16px Anton")), true);
        assert.equal(await page.locator(".studio").getAttribute("lang"), language === "zh" ? "zh-CN" : "en");
        assert.equal(await css(page.locator(".studio"), "colorScheme"), theme);
        await capture("product");
        await page.locator(".product-card").click();
        const nav = page.locator(".rail-item");
        for (const [i, name] of ["training","models","simulate","deploy"].entries()) {
          await nav.nth(i).click();
          assert.equal(await nav.nth(i).getAttribute("aria-current"), "page");
          assert.equal(await css(nav.nth(i),"backgroundColor"), "rgb(255, 210, 63)");
          assert.equal(await css(nav.nth(i),"color"), "rgb(16, 16, 24)");
          if (name === "simulate") await page.locator(".simulation-modes button").nth(1).click();
          await capture(name);
          if (i !== 0 && i !== 1) continue;
          const button = page.locator(".model-toolbar .primary").first();
          assert.equal(await css(button,"backgroundColor"), "rgb(255, 122, 47)");
          assert.equal(await css(button,"borderTopLeftRadius"), "0px");
          await button.click();
          const dialog = page.locator('[role="dialog"]').last();
          assert.match(await css(dialog,"boxShadow"), /5px 5px 0px/);
          await capture(name + "-dialog");
          await dialog.locator(i === 0 ? ".train-close" : ".ghost").last().click();
        }
        await page.close();
      }
    }
  } finally { await browser.close(); }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
