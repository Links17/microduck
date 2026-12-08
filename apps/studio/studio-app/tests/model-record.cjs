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
      let attempts=0, pauseDownload;
      function assertInstallLocation(location) {
        if(location!=="/custom/runtime") throw {code:3002,message:"unexpected installation location"};
      }
      window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(command,args)=>{
        if(command==="product_thumbnail") return "data:image/png;base64,iVBORw0KGgo=";
        if(command==="models_list") return [model, {...model,id:"two",kind:"onnx",name:"walking.onnx",file:"walking.onnx",contract:{name:"legacy",observation:61,action:14,recurrent:false}}];
        if(command==="export_runtime_folder") return "/mac/runtimes";
        if(command==="model_choose_file") return "/custom/runtime";
        if(command==="export_runtime_progress") return 27;
        if(command==="export_runtime_pause") { pauseDownload(null); return null; }
        if(command==="export_runtime_install") {
          assertInstallLocation(args.location);
          if(++attempts===1) return new Promise(resolve=>{pauseDownload=resolve;});
          if(attempts===2) throw {code:3002,message:"transfer interrupted"};
          return "/custom/runtime/project";
        }
        if(command==="model_project_tasks") return args.project==="/custom/runtime/project" ? ["Walk","Mjlab-Velocity-Flat-Wonderduck"] : [];
        if(command==="model_path") return args.id==="two"?"/library/two.onnx":model.source;
        if(command==="viewer_defaults") return {project:"/project",models:[null,"/official/standing.onnx",null,null,null,null]};
        if(command==="models_resolve") return args.ids.map(id=>({kind:"onnx",path:"/library/"+id+".onnx"}));
        if(command==="viewer_start") {window.startedRequest=args.request; return {pid:123,width:960,height:540,command:"viewer"};}
        if(command==="viewer_status") return {running:true,pid:123,time:1,logs:[]};
        if(command==="viewer_input") window.lastInput=args.request;
        return [];
      }}};
    });
    await page.goto("http://127.0.0.1:"+server.address().port);
    await page.locator(".product-card").click();
    await page.locator(".rail-item").nth(1).click();
    const rows=page.locator(".model-list .model-row");
    const row=rows.first();
    await row.waitFor();
    assert.match(await row.innerText(),/walk\.pt/);
    assert.match(await row.innerText(),/PT/);
    assert.equal(await page.locator(".rail-product-art img").count(),1);
    assert.equal(await page.locator(".model-detail .form-actions svg").count(),2);
    await page.locator(".model-row-remove").first().click();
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
      await page.locator(".model-row-remove").first().click();
      assert.match(await dialog.innerText(), /原始文件会保留|original file/i);
      await dialog.locator(".ghost").click();
    }
    await page.locator(".model-toolbar button").last().click();
    await dialog.locator(".model-select select").click();
    assert.equal(await dialog.getByRole("listbox").getByRole("option").count(),7);
    await dialog.getByRole("listbox").getByRole("option").nth(1).click();
    assert.equal(await dialog.locator(".model-select select").inputValue(),"0");
    await dialog.locator("button[type=submit]").click();
    await dialog.locator(".model-import-toast").waitFor();
    assert.match(await dialog.locator(".model-import-toast").innerText(), /绝对路径|absolute path/i);
    await dialog.locator(".form-actions .ghost").click();
    await page.locator(".model-toolbar button").first().click();
    await dialog.locator("button[type=submit]").click();
    const prepare=page.locator(".export-runtime-dialog");
    await prepare.waitFor();
    assert.match(await prepare.innerText(),/1.53 GB/);
    await prepare.locator("button").last().click();
    await dialog.locator("button[type=submit]").click();
    await prepare.locator("button").first().click();
    await prepare.locator("button").nth(1).click();
    await prepare.getByRole("status").filter({hasText:/27%/}).waitFor();
    await prepare.getByRole("button",{name:/暂停下载|Pause download/i}).click();
    await prepare.getByRole("button",{name:/继续下载|Resume download/i}).click();
    assert.match(await prepare.getByRole("alert").innerText(),/3002/);
    await prepare.getByRole("button",{name:/安装并继续|Install and continue/i}).click();
    await prepare.waitFor({state:"hidden"});
    await page.waitForFunction(()=>Array.from(document.querySelectorAll(".model-export-dialog select option")).some(o=>o.value==="Walk"));
    await dialog.locator(".export-task-field select").click();
    await dialog.getByRole("option",{name:/行走|Walking/}).filter({visible:true}).click();
    await dialog.locator(".export-task-info summary").click();
    assert.match(await dialog.locator(".export-task-info").innerText(),/前进、侧移与转向|sideways/);
    await dialog.locator("summary").last().click();
    const settings=dialog.locator(".model-project-actions button").last();
    assert.equal(await settings.getAttribute("aria-expanded"),"false");
    await settings.click();
    assert.equal(await settings.getAttribute("aria-expanded"),"true");
    await dialog.locator(".form-actions .ghost").click();
    await rows.last().click({button:"right"});
    await dialog.locator(".modal-close").waitFor();
    assert.match(await dialog.innerText(), /publish|发布/i);
    await dialog.locator(".modal-close").click();
    await rows.last().click();
    await detail.locator(".form-actions button.primary").click();
    await page.waitForFunction(()=>window.startedRequest?.slots.walking?.path==="/library/two.onnx");
    assert.equal(await page.evaluate(()=>window.startedRequest.slots.standing ?? null), null);
    await page.reload();
    await page.locator(".product-card").click();
    await page.locator(".rail-item").nth(1).click();
    await rows.last().click();
    const settingsPanel=page.locator(".simulation-action-settings");
    await settingsPanel.locator("summary").click();
    await settingsPanel.locator("select").first().selectOption("4");
    await settingsPanel.locator("button").click();
    await detail.locator(".form-actions button.primary").click();
    await page.waitForFunction(()=>window.startedRequest?.slots.kickLeft?.path==="/library/two.onnx");
    await page.reload();
    await page.locator(".product-card").click();
    await page.locator(".rail-item").nth(1).click();
    await rows.last().click();
    await settingsPanel.locator("summary").click();
    assert.equal(await settingsPanel.locator("select").first().inputValue(),"4");
    await settingsPanel.locator("select").first().selectOption("custom");
    await settingsPanel.locator("input").first().fill("翻滚");
    await settingsPanel.locator("select").last().selectOption("hold");
    await settingsPanel.locator("button").click();
    await detail.locator(".form-actions button.primary").click();
    await page.getByRole("button",{name:"翻滚",exact:true}).click();
    await page.waitForFunction(()=>window.lastInput?.command==="action");
    assert.deepEqual(await page.evaluate(()=>window.lastInput.args),["/library/two.onnx",0]);
    await page.getByRole("button",{name:/退出动作|Exit action/}).click();
    await page.waitForFunction(()=>window.lastInput?.command==="endAction");
    console.log("Action replacement, persistence, custom trigger and exit passed.");
    console.log("Model record, source file details, rename and removal dialog passed.");
  } finally { if(browser) await browser.close(); server.close(); }
}
run().catch(error=>{console.error(error);process.exitCode=1;});
