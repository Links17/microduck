// Run against a Trunk build. Set PLAYWRIGHT_MODULE and CHROME_EXECUTABLE
// when using an existing playwright-core installation and local Chrome.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const assert = require("node:assert/strict");

async function run() {
  const dist = path.resolve(__dirname, "../ui/dist");
  const types = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm", ".css": "text/css", ".png":"image/png" };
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
      window.scanned=0;
      window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(command,args)=>{
        if(command==="nearby_robots") return window.scanned++===0?{devices:19,unnamed:13,robots:[]}:{devices:2,unnamed:0,robots:[{name:"duck-offline",address:null,needs_wifi:true},{name:"duck-test",address:"192.0.2.10",needs_wifi:false}]};
        if(command==="robot_wifi") {
          if(args.name!=="duck-offline") throw Error("wrong robot");
          if(args.action==="scan") {
            await new Promise(resolve=>{window.finishWifiScan=resolve;});
            return {networks:["Test Wi-Fi"]};
          }
          if(args.action==="status") throw {code:1001,message:"Bluetooth timed out"};
          window.joined=args;
          return {state:"connected",ip4:"192.0.2.42"};
        }
        if(command==="connect") {window.connectedTo=args.request;return {generation:1,kind:"lan",endpoint:"192.0.2.10:8443"};}
        if(command==="models_list") return [{id:"walk-id",kind:"onnx",slot:"walking",name:"Walking policy",file:"walk.onnx",sha256:"b".repeat(64),origin:"imported",bytes:100,importedAt:1}];
        if(command==="deployment_inspect") return [slot];
        if(command==="deployment_apply") {window.applied=args;return {...slot,path:"/robot/new.onnx",sha256:"b".repeat(64)};}
        return [];
      }}};
    });
    await page.goto("http://127.0.0.1:"+server.address().port);
    assert.equal(await page.locator(".product-top .brand-mark").getAttribute("src"), "microduck-art/sticker.webp");
    assert.match(await page.locator(".product-art").innerHTML(), /microduck-art/);
    await page.locator(".product-card").click();
    const simulator=page.locator("iframe.official-simulator");
    assert.equal(await simulator.count(),1);
    assert.equal(await simulator.getAttribute("src"),"official-simulator/index.html?boot=1");
    await page.getByRole("button",{name:/本地模型仿真|Local model simulation/}).click();
    await page.locator(".sim-picker").waitFor();
    await page.getByRole("button",{name:/官方仿真器|Official simulator/}).click();
    await simulator.waitFor();
    const geometry = () => page.evaluate(() => {
      const selectors = [".rail", ".rail-product", ".rail-nav", ".stage"];
      return selectors.map(selector => {
        const {x, y, width, height} = document.querySelector(selector).getBoundingClientRect();
        return [x, y, width, height];
      });
    });
    const initialGeometry = await geometry();
    for (const item of await page.locator(".rail-item").all()) {
      await item.click();
      assert.deepEqual(await geometry(), initialGeometry, "Navigation moved the workspace frame");
    }
    await page.locator(".rail-item").last().click();
    const panel=page.locator(".console-deploy");
    assert.equal(await panel.locator(".slot-card").count(),6);
    await page.waitForFunction(() => [...document.querySelectorAll(".console-deploy .slot-thumb")].every(img => img.src.includes("/microduck-art/") && img.naturalWidth > 0));
    const submit=panel.locator(".deploy-submit button");
    assert.equal(await submit.isDisabled(),true);
    await panel.locator(".wonderduck-connection summary").click();
    await panel.locator(".deploy-address button").click();
    await panel.getByRole("alert").waitFor();
    await panel.locator(".slot-select").first().click();
    await panel.getByRole("button",{name:/Walking policy/}).click();
    assert.equal(await submit.isDisabled(),true);
    await panel.locator(".deploy-address input").first().fill("127.0.0.1");
    await panel.locator(".deploy-address button").click();
    await panel.locator(".deploy-status.online").waitFor();
    await submit.click();
    await panel.locator(".deploy-scroll details summary").click();
    assert.match(await panel.locator(".deploy-scroll details").innerText(),/new.onnx/);
    assert.equal(await page.evaluate(()=>window.applied.modelId),"walk-id");
    await panel.locator(".deploy-unpick").click();
    assert.equal(await submit.isDisabled(),true);
    await panel.getByRole("button",{name:/连接我的 Microduck|Connect my Microduck/}).click();
    const dialog=page.getByRole("dialog");
    await dialog.getByRole("button",{name:/查找附近的 Microduck|Find nearby Microducks/}).click();
    await dialog.getByRole("status").filter({hasText:/19.*13/}).waitFor();
    await dialog.getByRole("button",{name:/查找附近的 Microduck|Find nearby Microducks/}).click();
    const robots=dialog.locator(".nearby-device");
    await robots.last().waitFor();
    await dialog.getByRole("button",{name:/配置 Wi-Fi|Set up Wi-Fi/}).first().click({timeout:3000});
    await dialog.getByRole("button",{name:/查看网络状态|Check network status/}).click();
    await dialog.locator(".wifi-setup fieldset [role=status]").filter({hasText:"[1001] Bluetooth timed out"}).waitFor();
    await dialog.getByRole("button",{name:/扫描网络|Scan networks/}).click();
    const scanning=dialog.getByRole("button",{name:/正在扫描网络|Scanning networks/});
    await scanning.waitFor();
    assert.equal(await scanning.isDisabled(),true);
    await page.evaluate(()=>window.finishWifiScan());
    await dialog.locator(".wifi-setup select").selectOption("Test Wi-Fi");
    await dialog.locator(".wifi-setup input[type=password]").first().fill("test-password");
    await dialog.getByRole("button",{name:/加入网络|Join network/}).click();
    await dialog.getByText(/192.0.2.42/).first().waitFor();
    assert.equal(await page.evaluate(()=>window.joined.ssid),"Test Wi-Fi");
    await robots.first().getByRole("button",{name:/^连接这台$|^Connect$/}).click();
    await page.waitForFunction(()=>window.connectedTo?.host==="192.0.2.42");
    assert.equal(await page.evaluate(()=>window.connectedTo.port),8443);
    console.log("Nearby selection, missing Wi-Fi and official Microduck connection passed.");
    console.log("Deployment selection, connection, confirmed readback and clearing passed.");
  } finally { if(browser) await browser.close(); server.close(); }
}
run().catch(error=>{console.error(error);process.exitCode=1;});
