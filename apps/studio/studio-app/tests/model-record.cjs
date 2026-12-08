// Run against a Trunk build. Set PLAYWRIGHT_MODULE and CHROME_EXECUTABLE
// when using an existing playwright-core installation and local Chrome.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const assert = require("node:assert/strict");

async function run() {
  const dist = path.resolve(__dirname, "../ui/dist");
  const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".css": "text/css" };
  const server = createServer(async (req, res) => {
    const name = path.basename(req.url.split("?")[0]) || "index.html";
    try {
      const data = await readFile(path.join(dist, name));
      res.writeHead(200, { "Content-Type": types[path.extname(name)] || "application/octet-stream" }).end(data);
    } catch { res.writeHead(404).end(); }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  let browser;
  try {
    browser = await chromium.launch({ executablePath: process.env.CHROME_EXECUTABLE });
    const page = await browser.newPage();
    page.setDefaultTimeout(10000);
    await page.addInitScript(() => {
      const model={id:"one",sha256:"a".repeat(64),kind:"checkpoint",name:"Walking policy",file:"walk.pt",bytes:4,origin:"imported",source:"/tmp/walk.pt",importedAt:1};
      window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(command)=>{
        if(command==="models_list") return [model];
        if(command==="model_path") return model.source;
        if(command==="viewer_defaults") return {project:"/project"};
        return [];
      }}};
    });
    await page.goto("http://127.0.0.1:"+server.address().port);
    await page.locator(".product-card").click();
    await page.locator(".rail-item").nth(1).click();
    const row=page.locator(".model-list .model-row");
    await row.waitFor();
    assert.match(await row.innerText(),/walk\.pt/);
    assert.match(await row.innerText(),/PT/);
    await page.locator(".model-row-remove").click();
    const dialog=page.getByRole("dialog");
    assert.match(await dialog.innerText(),/原始文件会保留|original file/i);
    await dialog.locator(".ghost").click();
    const detail=page.locator(".model-detail");
    await detail.locator("summary").click();
    assert.match(await detail.innerText(),/登记时间|Registered/);
    await detail.locator(".form-actions button").first().click();
    assert.equal(await dialog.locator("input").inputValue(),"Walking policy");
    await dialog.locator(".ghost").click();
    for (const action of [1, 0, 1]) {
      await page.locator(".rail-user").click();
      await page.locator(".account-actions button").nth(action).click();
      await page.locator(".modal-close").click();
      assert.match(await row.innerText(), /walk\.pt/);
      await page.locator(".model-row-remove").click();
      assert.match(await dialog.innerText(), /原始文件会保留|original file/i);
      await dialog.locator(".ghost").click();
    }
    console.log("Model record, source file details, rename and removal dialog passed.");
  } finally { if(browser) await browser.close(); server.close(); }
}
run().catch(error=>{console.error(error);process.exitCode=1;});
