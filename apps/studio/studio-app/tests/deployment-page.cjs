// Run against a Trunk build. Set PLAYWRIGHT_MODULE and CHROME_EXECUTABLE
// when using an existing playwright-core installation and local Chrome.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const assert = require("node:assert/strict");

async function run() {
  const dist = path.resolve(__dirname, "../ui/dist");
  const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".css": "text/css", ".png":"image/png" };
  const server = createServer(async (req, res) => {
    const name = req.url.split("?")[0].slice(1) || "index.html";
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
      const slot={id:"walk",path:"/robot/walk.onnx",sha256:"a".repeat(64),active:false};
      window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(command,args)=>{
        if(command==="models_list") return [{id:"walk-id",kind:"onnx",slot:"walking",name:"Walking policy",file:"walk.onnx",sha256:"b".repeat(64),origin:"imported",bytes:100,importedAt:1}];
        if(command==="deployment_inspect") return [slot];
        if(command==="deployment_apply") {window.applied=args;return {...slot,path:"/robot/new.onnx",sha256:"b".repeat(64)};}
        return [];
      }}};
    });
    await page.goto("http://127.0.0.1:"+server.address().port);
    await page.locator(".product-card").click();
    await page.locator(".rail-item").last().click();
    const panel=page.locator(".console-deploy");
    assert.equal(await panel.locator(".slot-card").count(),6);
    const submit=panel.locator(".deploy-submit button");
    assert.equal(await submit.isDisabled(),true);
    await panel.locator(".deploy-address button").click();
    await panel.getByRole("alert").waitFor();
    await panel.locator(".slot-select").first().click();
    await panel.getByRole("button",{name:/Walking policy/}).click();
    assert.equal(await submit.isDisabled(),true);
    await panel.locator(".deploy-address input").first().fill("127.0.0.1");
    await panel.locator(".deploy-address button").click();
    await panel.locator(".deploy-status.online").waitFor();
    await submit.click();
    await panel.locator("details summary").click();
    assert.match(await panel.locator("details").innerText(),/new.onnx/);
    assert.equal(await page.evaluate(()=>window.applied.modelId),"walk-id");
    await panel.locator(".deploy-unpick").click();
    assert.equal(await submit.isDisabled(),true);
    console.log("Deployment selection, connection, confirmed readback and clearing passed.");
  } finally { if(browser) await browser.close(); server.close(); }
}
run().catch(error=>{console.error(error);process.exitCode=1;});
