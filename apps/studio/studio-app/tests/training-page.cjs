// Run against a Trunk build. Set PLAYWRIGHT_MODULE and CHROME_EXECUTABLE
// when using an existing playwright-core installation and local Chrome.
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");
const assert = require("node:assert/strict");

async function run() {
  const dist = path.resolve(__dirname, "../ui/dist");
  const types = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "application/wasm", ".css": "text/css" };
  const server = createServer(async (req, res) => {
    const name = new URL(req.url,"http://localhost").pathname.slice(1) || "index.html";
    if (name.split("/").includes("..")) { res.writeHead(400).end(); return; }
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
      const target = {kind:"local", uv:"uv", root:"/project"};
      let managed;
      let record, running = false, attempts = 0;
      const view = () => ({ record, progress:{}, curve:[], logs:["training log"] });
      window.__TAURI__ = {event:{listen:async()=>()=>{}},core:{invoke:async (command, args) => {
        switch(command) {
          case "viewer_defaults": return {project:"/project",models:[],scene:null};
          case "training_connect":
            if (++attempts === 1) throw {code:5001,message:"connection refused"};
            return "ssh://tester@localhost:2222";
          case "training_tasks": return ["Mjlab-Walk-Test"];
          case "gpu_jobs": return managed ? [managed] : [];
          case "gpu_plans": return JSON.parse(localStorage.getItem("plans") || "[]");
          case "gpu_resolve_plan":
          case "gpu_save_plan": {
            const plan={id:"a".repeat(64),goal:args.goal,task:args.goal==="翻滚"?"Mjlab-Roulade-Flat-MicroDuck":null,bundle:"bundle"};
            if(command==="gpu_save_plan") localStorage.setItem("plans",JSON.stringify([plan]));
            return plan;
          }
          case "gpu_catalog": return {tasks:["Mjlab-Velocity-Flat-MicroDuck","Mjlab-Roulade-Flat-MicroDuck"],gpus:["v-32g-p"]};
          case "gpu_submit":
            managed={...args.spec,id:"1234567890abcdef1234567890abcdef",phase:"training",resource:"allocated",created_ms:2,
              iteration:2,message:"Learning iteration 2",artifacts:[],samples:[{iteration:1,reward:-0.8,episode_length:23,eta:"00:00:01"},{iteration:2,reward:0.1,episode_length:36,eta:"00:00:00"}]};
            return managed;
          case "gpu_job": return managed;
          case "gpu_cancel": managed={...managed,phase:"cancelled",resource:"released"};return managed;
          case "training_history": return record ? [record] : [];
          case "training_status": return {running,view:record ? view() : null};
          case "training_start":
            record={id:"test-run",task:args.request.task,target,iterations:1,numEnvs:1,seed:42,saveInterval:1,runName:"walk-run",startedAt:1,phase:"running",logFile:"/tmp/train.log"};
            running=true; return view();
          case "training_stop": running=false; record={...record,phase:"stopped",finishedAt:2}; return view();
          case "training_job": return {...view(),checkpoints:[1]};
          default: return null;
        }
      }}};
    });
    await page.goto("http://127.0.0.1:"+server.address().port);
    await page.locator(".product-card").click();
    await page.locator(".sim-console").getByRole("button",{name:"教鸭子一个动作"}).click();
    await page.getByRole("dialog",{name:"教鸭子一个动作"}).getByRole("button",{name:"关闭"}).click();
    const panel=page.locator(".training-panel"), newTask=panel.getByRole("button",{name:"新建训练"});
    await panel.locator(".model-empty").waitFor();
    assert.equal(await panel.locator(".train-sidebar select option").count(),10);
    await newTask.click();
    await page.locator(".train-choose button").filter({hasText:"SSH"}).click();
    const cloud=page.locator(".cloud-dialog"), submit=cloud.locator("button[type=submit]");
    await submit.click();
    assert.ok((await cloud.locator("[role=alert]").innerText()).length);
    const fields=cloud.locator("input:not([type=checkbox])");
    await fields.nth(0).fill("localhost"); await fields.nth(1).fill("2222");
    await fields.nth(2).fill("tester"); await fields.nth(3).fill("fixture");
    await submit.click();
    await cloud.locator("[role=alert]").filter({hasText:"connection refused"}).waitFor();
    await submit.click();
    const config=page.locator(".train-config");
    await config.waitFor(); await config.locator(".train-close").click();
    await newTask.click(); await page.locator(".train-choose button").filter({hasText:"本机训练"}).click();
    await config.locator("select option").filter({hasText:"Mjlab-Walk-Test"}).waitFor({state:"attached"});
    await config.locator("button[type=submit]").click();
    const list=panel.locator(".history-row");
    await list.waitFor(); await panel.locator(".train-detail .secondary").click();
    await panel.locator(".train-detail").getByRole("button",{name:/model_1.pt/}).waitFor();
    await panel.locator(".train-sidebar select").selectOption("running"); assert.equal(await list.count(),0);
    await panel.locator(".train-sidebar select").selectOption("stopped"); assert.equal(await list.count(),1);
    await panel.locator(".model-search input").fill("missing"); assert.equal(await list.count(),0);
    await panel.locator(".model-search input").fill("walk-run"); await list.locator("button").click();
    await panel.locator(".train-detail pre").filter({hasText:"training log"}).waitFor();
    await panel.locator(".train-sidebar select").selectOption("");
    await panel.locator(".model-search input").fill("");
    const teach=page.getByRole("button",{name:"教鸭子一个动作",exact:true});
    await teach.click({timeout:3500});
    const goal=page.getByLabel("我想让鸭子");
    await goal.fill("翻滚后走一米");
    await page.getByRole("button",{name:"查看方案"}).click();
    await page.getByText("当前目录没有完整匹配的任务").waitFor();
    assert.equal(await page.getByRole("button",{name:"配置云训练"}).count(),0);
    await goal.fill("翻滚");
    await page.getByRole("button",{name:"查看方案"}).click();
    await page.getByRole("button",{name:"预览已有动作"}).click();
    await page.locator("iframe[title='官方动作预览']").waitFor();
    assert.equal(await list.count(),1);
    await page.getByRole("button",{name:"结束预览"}).click();
    await page.getByRole("button",{name:"保存方案"}).click();
    await page.getByText("方案已保存").waitFor();
    await page.getByRole("dialog").getByRole("button",{name:"关闭"}).click();
    await teach.click();
    const savedPlans = page.getByLabel("已保存的方案");
    await savedPlans.click();
    const choices = page.getByRole("listbox");
    await choices.getByRole("option", {name:"翻滚"}).waitFor({timeout:2500});
    await page.keyboard.press("End");
    await page.keyboard.press("Escape");
    assert.equal(await goal.inputValue(),"");
    await savedPlans.press("Enter");
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    assert.equal(await goal.inputValue(),"翻滚");
    await page.getByRole("button",{name:"配置云训练"}).click();
    assert.equal(await page.getByLabel("训练目标").inputValue(),"Mjlab-Roulade-Flat-MicroDuck");
    assert.equal(await list.count(),1);
    await page.getByRole("dialog").getByRole("button",{name:"关闭"}).click();
    await newTask.click();
    await page.getByRole("button",{name:/SenseCraft GPU/}).click();
    const submitCloud=page.getByRole("button",{name:"提交云训练"});
    await page.getByRole("option",{name:/翻滚/}).waitFor({state:"attached"});
    assert.equal(await submitCloud.isDisabled(),true);
    await page.getByLabel("训练目标").selectOption("Mjlab-Roulade-Flat-MicroDuck");
    await submitCloud.click();
    const detail=panel.locator(".managed-detail");
    await detail.getByRole("progressbar").waitFor();
    assert.equal(await list.count(),2);
    assert.ok(await detail.locator(".curve").isVisible());
    assert.match(await detail.innerText(),/0.10/);
    await detail.getByRole("button",{name:"取消训练"}).click();
    await detail.getByText("已取消",{exact:true}).waitFor();
    await panel.locator(".model-search input").fill("SenseCraft GPU");
    assert.equal(await list.count(),1);
    await page.locator(".rail-user").click();
    await page.locator(".account-modal").getByRole("button",{name:"语言"}).click();
    await page.locator(".account-modal").getByRole("button",{name:"Close"}).click();
    assert.equal(await panel.locator(".model-search input").inputValue(),"SenseCraft GPU");
    await detail.getByText("Cancelled",{exact:true}).waitFor();
    await page.getByRole("button",{name:"Teach a behavior"}).click();
    await page.getByLabel("Saved plans").selectOption("a".repeat(64));
    await page.getByRole("heading",{name:"Roulade · Flat terrain"}).waitFor();
    console.log("Both teaching entry points, unsupported goals, preview, saving, reopening and training configuration passed.");
    console.log("SSH, local and SenseCraft training, job selection, metrics, filters, cancellation and language switching passed.");
  } finally {
    if (browser) await browser.close();
    server.close();
  }
}
run().catch(error=>{ console.error(error); process.exitCode=1; });
