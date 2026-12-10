import { heldOut, imitationTasks, replay, tasks, trial } from "./trials.mjs";
import { version } from "./behavior.mjs";

const params = new URLSearchParams(location.search);
if (params.has("lab"))
  mount().catch((error) => {
    const panel = document.querySelector(".laboratory-tools")?.shadowRoot;
    if (panel?.getElementById("retry")) {
      panel.getElementById("fields").disabled = true;
      panel.getElementById("status").textContent = error.message ?? String(error);
      panel.getElementById("retry").hidden = false;
      return;
    }
    const alert = document.createElement("p");
    alert.setAttribute("role", "alert");
    alert.textContent = error.message ?? String(error);
    document.body.append(alert);
  });

async function storage() {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open("studio-teaching", 1);
    req.onupgradeneeded = () => req.result.createObjectStore("records");
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  return async (key, value) => {
    const tx = db.transaction(
      "records",
      value === undefined ? "readonly" : "readwrite",
    );
    const store = tx.objectStore("records"),
      req = value === undefined ? store.get(key) : store.put(value, key);
    return new Promise((resolve, reject) => {
      tx.oncomplete = () => resolve(req.result);
      tx.onabort = () => reject(tx.error);
    });
  };
}

async function mount() {
  await import("./choice-menu.mjs");
  const lang = (zh, en) => (params.get("lang") === "en" ? en : zh);
  const invoke = window.parent.__TAURI__?.core.invoke;
  const labels = {
    walk: lang("前进一米", "Walk one metre"),
    sit: lang("坐下再站起", "Sit and stand"),
    roll: lang("完整翻滚", "Forward roll"),
    sequence: lang("翻滚 → 站稳 → 走一米", "Roll → stand → walk one metre"),
  };
  const host = document.createElement("aside");
  host.className = "laboratory-tools";
  host.setAttribute("aria-label", lang("行为评测工具", "Behavior test controls"));
  document.body.classList.add("behavior-workspace");
  document.documentElement.lang = lang("zh-CN", "en");
  document.body.append(host);
  const studio = window.parent.document.querySelector(".studio");
  if (studio && !studio.classList.contains("dark"))
    host.dataset.theme = "light";
  const panel = host.attachShadow({ mode: "open" });
  panel.innerHTML = `<link rel="stylesheet" href="./laboratory.css">
    <div class="inspector"><fieldset id="fields">
      <section>
        <h2>${lang("行为评测", "Behavior tests")}</h2>
        <label>${lang("验收目标", "Behavior target")}<select class="studio-choice" id="task" aria-describedby="criteria"></select></label>
        <p id="criteria"></p>
        <label>${lang("候选模型 · 可选 ONNX", "Candidate model · optional ONNX")}
          <span class="file-picker"><input type="file" accept=".onnx" id="model"><span>${lang("选择 ONNX 文件…", "Choose an ONNX file…")}</span></span>
        </label>
        <p id="models"></p>
        <button id="test" class="primary">${lang("开始同条件评测", "Run paired tests")}</button>
        <div id="results"></div>
      </section>
      <div id="demos">
        <section>
          <h2>${lang("示范学习", "Learn from demonstrations")}</h2>
          <div class="actions"><button id="record">${lang("录制已有策略示范", "Record reference demonstration")}</button>
            <button id="correct"></button><button id="manual">${lang("自己操控录制", "Record my driving")}</button></div>
          <p id="count"></p><ul id="episodes"></ul>
        </section>
        <section>
          <h2>${lang("模仿训练", "Imitation training")}</h2>
          <label>${lang("训练起点", "Starting policy")}<select class="studio-choice" id="init"><option value="official">${lang("从官方动作开始学", "Transfer official skills")}</option><option value="scratch">${lang("仅从示范学习", "Learn from demonstrations only")}</option></select></label>
          <div class="training-fields"><label>GPU<select class="studio-choice" id="gpu"></select></label>
            <label>${lang("学习轮数", "Training epochs")}<input type="number" value="100" min="1" max="100000" id="epochs"></label></div>
          <p id="training-help"></p>
          <button id="train" class="primary" aria-describedby="training-help">${lang("提交付费 GPU 模仿训练", "Submit paid GPU imitation training")}</button>
        </section>
      </div>
    </fieldset>
    <footer><output role="status" id="status"></output><button id="retry" hidden>${lang("重新启动仿真", "Retry simulator")}</button><button id="stop" hidden>${lang("停止", "Stop")}</button></footer></div>`;
  const el = (id) => panel.getElementById(id);
  el("retry").onclick = () => location.reload();
  el("fields").disabled = true;
  for (const [key, label] of Object.entries(labels))
    el("task").add(new Option(label, key));
  el("task").value = Object.hasOwn(tasks, params.get("lab"))
    ? params.get("lab")
    : "walk";
  let candidate,
    baseline,
    job,
    active,
    report = [],
    episodes = [],
    submission;
  let demonstrationAttempt = 0;
  function nextSeed() {
    const used = new Set(episodes.map((e) => e.seed));
    let seed;
    do {
      seed = 5 + 6 * demonstrationAttempt++;
    } while (used.has(seed));
    return seed;
  }
  let current = el("task").value;
  const db = await storage();
  const demoKey = () => version + "/demo/" + current;
  const scoreKey = () =>
    [
      version,
      "forward-roll-v2",
      current,
      baseline?.id ?? "official",
      candidate?.id ?? "none",
    ].join("/");
  const state = (text) => (el("status").textContent = text);
  const formatPhase = (p) =>
    ({
      roll: lang("翻滚", "roll"),
      walk: lang("行走", "walk"),
      sit: lang("坐下", "sit"),
      rise: lang("起身", "rise"),
      stand: lang("站稳", "stand"),
      complete: lang("完成", "complete"),
    })[p] ?? p;
  function draw() {
    el("test").disabled =
      Boolean(params.get("job") || params.get("library")) && !candidate;
    el("criteria").textContent = {
      walk: lang(
        "向前 1 米，侧偏不超过 25 厘米，全程保持直立。",
        "Walk 1 m within 25 cm of the target line and stay upright.",
      ),
      sit: lang(
        "坐低至少 1.8 厘米并保持 0.3 秒，然后站稳 0.5 秒。",
        "Lower the body at least 1.8 cm for 0.3 s, then stand steadily for 0.5 s.",
      ),
      roll: lang(
        "经过倒置姿态，沿前滚方向转过至少 315°，然后站稳 0.5 秒。",
        "Pass through inversion, rotate at least 315° in the roll plane, then stand steadily for 0.5 s.",
      ),
      sequence: lang(
        "翻滚、站稳 0.5 秒后开始计距。向前走满 1 米，侧偏不超过 25 厘米，途中再次摔倒判失败。",
        "Roll and stand steadily for 0.5 s. Then walk 1 m within 25 cm of the target line without another fall.",
      ),
    }[current];
    const total = heldOut.length * (candidate ? 2 : 1);
    el("test").textContent =
      report.length > 0 && report.length < total
        ? lang("继续上次评测", "Resume interrupted tests")
        : lang("开始同条件评测", "Run paired tests");
    el("models").textContent =
      lang("基线", "Baseline") +
      " · " +
      (baseline?.name ?? lang("官方策略", "Official policy")) +
      (candidate ? "\n" + lang("候选", "Candidate") + " · " + candidate.name : "");
    el("demos").hidden = !Object.hasOwn(imitationTasks, current);
    el("correct").hidden = !candidate;
    el("correct").textContent = lang(
      "录制纠正示范",
      "Record corrective demonstration",
    );
    el("manual").hidden = current !== "walk";
    el("count").textContent =
      lang("已保存示范", "Saved episodes") + " · " + episodes.length + "/16";
    const missing = Math.max(0, 2 - episodes.length);
    const trainingHelp = missing
      ? lang(`再保存 ${missing} 段示范即可用于训练。`, `Save ${missing} more ${missing === 1 ? "episode" : "episodes"} for training.`)
      : !el("gpu").value ? lang("需要选择可用 GPU。", "Select an available GPU.") : "";
    el("training-help").textContent = trainingHelp;
    el("train").disabled = Boolean(trainingHelp);
    el("results").replaceChildren();
    el("episodes").replaceChildren();
    function line(list, text, episode, index) {
      const li = document.createElement("li");
      const description = document.createElement("span");
      description.textContent = text;
      const actions = document.createElement("div");
      actions.className = "row-actions";
      li.append(description, actions);
      const button = document.createElement("button");
      button.textContent = lang("回放", "Replay");
      button.disabled = !!active;
      button.onclick = () =>
        operate((signal) => replay(window.rl, episode, signal));
      actions.append(button);
      if (index !== undefined) {
        const remove = document.createElement("button");
        remove.textContent = lang("移除示范", "Remove episode");
        remove.disabled = !!active;
        remove.onclick = () =>
          operate(async () => {
            const next = episodes.filter((_, i) => i !== index);
            await db(demoKey(), next);
            episodes = next;
            submission = null;
          });
        actions.append(remove);
      }
      if (index === undefined) li.dataset.outcome = episode.passed ? "pass" : "fail";
      list.append(li);
    }
    for (const source of ["baseline", "candidate"]) {
      const rows = report.filter((row) => row.source === source);
      if (!rows.length) continue;
      const title = document.createElement("h3");
      title.textContent =
        (source === "baseline"
          ? lang("基线", "Baseline")
          : lang("候选", "Candidate")) +
        " · " +
        rows.filter((row) => row.passed).length +
        "/" +
        rows.length;
      const list = document.createElement("ul");
      el("results").append(title, list);
      for (const row of rows)
        line(
          list,
          "#" +
            row.seed +
            " · " +
            (row.passed
              ? lang("通过", "Passed")
              : formatPhase(row.phase) +
                " · " +
                {
                  timeout: lang("超时", "timeout"),
                  fall: lang("摔倒", "fell"),
                  nonfinite: lang("数值异常", "nonfinite"),
                }[row.reason]) +
            " · " +
            row.seconds.toFixed(2) +
            " s · " +
            row.distance.toFixed(2) +
            " m",
          row,
        );
    }
    episodes.forEach((episode, i) =>
      line(
        el("episodes"),
        lang("示范", "Episode") +
          " " +
          (i + 1) +
          " · " +
          episode.frames.length +
          lang(" 步", " steps"),
        episode,
        i,
      ),
    );
  }
  async function restore() {
    episodes = (await db(demoKey())) ?? [];
    report = (await db(scoreKey())) ?? [];
    draw();
  }
  async function operate(fn) {
    if (active) return;
    active = new AbortController();
    el("fields").disabled = true;
    el("stop").hidden = false;
    draw();
    try {
      await fn(active.signal);
    } catch (e) {
      state(
        active.signal.aborted
          ? lang("已停止", "Stopped")
          : (e.message ?? String(e)),
      );
    } finally {
      active = null;
      el("fields").disabled = false;
      el("stop").hidden = true;
      draw();
    }
  }
  el("stop").onclick = () => active?.abort();
  const started = performance.now();
  while (!window.rl?.lab) {
    const boot = window.__store?.getState();
    if (boot?.bootFailed) {
      throw new Error(lang("仿真启动失败", "Simulator startup failed") + " · " + boot.bootError);
    }
    const slow = performance.now() - started >= 90000;
    const stage = window.__gameApi?.bootStage?.();
    const message = slow
      ? lang("仿真尚未就绪，可以继续等待或重新启动。", "The simulator is taking longer to start. Wait or retry.")
      : lang("正在加载官方仿真…", "Loading the official simulator…");
    const text = stage ? message + " · " + stage : message;
    if (el("status").textContent !== text) state(text);
    el("retry").hidden = !slow;
    await new Promise((r) => setTimeout(r, 200));
  }
  el("retry").hidden = true;
  state(lang("正在读取评测配置…", "Loading test settings…"));
  const sim = window.rl;
  async function model(bytes, name) {
    const data = new Uint8Array(bytes),
      digest = await crypto.subtle.digest("SHA-256", data);
    const id = Array.from(new Uint8Array(digest), (b) =>
      b.toString(16).padStart(2, "0"),
    ).join("");
    const session = await sim.ort.InferenceSession.create(data, {
      executionProviders: ["wasm"],
    });
    if (session.inputNames.length !== 1 || session.outputNames.length !== 1) {
      await session.release();
      throw new Error(
        lang(
          "需要单输入 61 维、单输出 14 维的 Alpha 策略",
          "Expected a single-input/output 61-to-14 alpha policy",
        ),
      );
    }
    return { session, id, name };
  }
  async function fromJob(id) {
    const item = await invoke("gpu_import", { id, name: "policy.onnx" });
    return model(
      await invoke("simulation_model_bytes", { id: item.id }),
      item.name,
    );
  }
  if (invoke) {
    try {
      if (params.get("library")) {
        const id = params.get("library");
        candidate = await model(
          await invoke("simulation_model_bytes", { id }),
          lang("模型库策略", "Library policy") + " · " + id,
        );
      }
      const catalog = await invoke("gpu_catalog");
      for (const gpu of catalog.gpus) el("gpu").add(new Option(gpu, gpu));
      if (params.get("job")) {
        job = await invoke("gpu_job", { id: params.get("job") });
        candidate = await fromJob(job.id);
        if (job.parent_job) {
          const parent = await invoke("gpu_job", { id: job.parent_job });
          if (parent.artifacts.some((a) => a.name === "policy.onnx"))
            baseline = await fromJob(parent.id);
        }
      }
      state("");
    } catch (e) {
      state(e.message ?? String(e));
    }
  } else
    state(
      lang(
        "可在本地评测；桌面端可提交云训练。",
        "Local testing available. Submit cloud jobs from Studio.",
      ),
    );
  el("fields").disabled = false;
  await restore();
  el("task").disabled = !!params.get("job");
  el("task").onchange = () =>
    operate(async () => {
      current = el("task").value;
      demonstrationAttempt = 0;
      submission = null;
      await restore();
      state("");
    });
  el("model").onchange = () =>
    operate(async () => {
      const file = el("model").files[0];
      if (!file) return;
      const next = await model(await file.arrayBuffer(), file.name);
      await candidate?.session.release();
      candidate = next;
      await restore();
      state("");
    });
  el("test").onclick = () =>
    operate(async (signal) => {
      const resume =
        report.length > 0 &&
        report.length < heldOut.length * (candidate ? 2 : 1);
      if (!resume) {
        report = [];
        await db(scoreKey(), report);
      }
      for (const seed of heldOut) {
        for (const [source, actor] of [
          ["baseline", baseline],
          ...(candidate ? [["candidate", candidate]] : []),
        ]) {
          if (
            resume &&
            report.some((row) => row.seed === seed && row.source === source)
          )
            continue;
          state(lang("正在评测", "Testing") + " · " +
            (source === "baseline" ? lang("基线", "Baseline") : lang("候选", "Candidate")) + " #" + seed);
          const episode = await trial(sim, current, seed, {
            session: actor?.session,
            signal,
          });
          report = report.filter(
            (row) => row.seed !== seed || row.source !== source,
          );
          report.push({ ...episode, source });
          await db(scoreKey(), report);
          draw();
        }
      }
      state(
        lang(
          "评测已保存。可回放每个起点。",
          "Tests saved. Each starting condition can be replayed.",
        ),
      );
    });
  async function saveEpisode(episode) {
    episodes = [...episodes, episode];
    await db(demoKey(), episodes);
    submission = null;
    draw();
  }
  const record = (corrections) =>
    operate(async (signal) => {
      if (episodes.length >= 16)
        throw new Error(lang("已录满 16 段", "16 episodes already recorded"));
      const seed = nextSeed();
      state(lang("正在录制官方策略…", "Recording the reference policy…"));
      const episode = await trial(sim, current, seed, {
        record: true,
        corrections,
        session: corrections ? candidate.session : null,
        signal,
        pace: true,
      });
      if (!episode.passed) {
        state(
          lang("示范未达标", "Demonstration failed") +
            " · " +
            formatPhase(episode.phase),
        );
        return;
      }
      await saveEpisode(episode);
      state(lang("示范已保存", "Demonstration saved"));
    });
  el("record").onclick = () => record(false);
  el("correct").onclick = () => record(true);
  el("manual").onclick = () =>
    operate(async (signal) => {
      if (episodes.length >= 16)
        throw new Error(lang("已录满 16 段", "16 episodes already recorded"));
      const seed = nextSeed(),
        initial = sim.lab.reset(seed),
        frames = [],
        poses = [initial];
      state(
        lang(
          "用方向键驾驶，点停止保存。",
          "Drive with the arrow keys. Stop to save.",
        ),
      );
      const keys = new Set(),
        down = (e) => keys.add(e.code),
        up = (e) => keys.delete(e.code),
        blur = () => keys.clear();
      window.addEventListener("keydown", down);
      window.addEventListener("keyup", up);
      window.addEventListener("blur", blur);
      try {
        while (!signal.aborted && frames.length < 1200) {
          const command = [
            0.42 *
              (Number(keys.has("ArrowUp")) - Number(keys.has("ArrowDown"))),
            0,
            Number(keys.has("ArrowLeft")) - Number(keys.has("ArrowRight")),
          ];
          const { obs, action, pose } = await sim.lab.tick(
            sim.sessions.walk,
            command,
            0,
          );
          frames.push({ tick: frames.length, phase: "walk", obs, action });
          poses.push(pose);
          await new Promise((r) => setTimeout(r, 20));
        }
      } finally {
        window.removeEventListener("keydown", down);
        window.removeEventListener("keyup", up);
        window.removeEventListener("blur", blur);
      }
      if (frames.length < 32) {
        state(
          lang(
            "示范过短，至少需要 32 步。",
            "Too short. Record at least 32 ticks.",
          ),
        );
        return;
      }
      await saveEpisode({
        version,
        task: current,
        seed,
        initial,
        poses,
        frames,
      });
      state(lang("已保存操控示范", "Driving episode saved"));
    });
  el("train").onclick = () =>
    operate(async () => {
      const iterations = Number(el("epochs").value);
      if (
        !Number.isInteger(iterations) ||
        iterations < 1 ||
        iterations > 100000
      )
        throw new Error(
          lang("学习轮数应在 1–100000 之间", "Epoch count must be 1–100000"),
        );
      const recording = {
        version,
        task: current,
        episodes: episodes.map(({ seed, initial, frames }) => ({
          seed,
          initial,
          frames,
        })),
      };
      if (el("init").value === "official") {
        const files = {
          walk: "BEST_alpha_walking.onnx",
          stand: "BEST_alpha_stand.onnx",
          roll: "roulade.onnx",
        };
        recording.references = {};
        for (const slot of current === "walk"
          ? ["walk"]
          : ["roll", "stand", "walk"]) {
          const response = await fetch("./policies/" + files[slot]);
          if (!response.ok)
            throw new Error(
              lang("读取官方策略失败", "Could not read the official policy"),
            );
          const bytes = new Uint8Array(await response.arrayBuffer());
          let binary = "";
          for (let i = 0; i < bytes.length; i += 8192)
            binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
          recording.references[slot] = btoa(binary);
        }
      }
      const { id } = await invoke("gpu_save_demonstration", { recording });
      const spec = {
        task: imitationTasks[current],
        demonstration: id,
        iterations,
        environments: 1,
        gpu: el("gpu").value,
      };
      if (
        current === "sequence" &&
        params.get("lab") === "sequence" &&
        params.get("plan")
      )
        spec.plan_id = params.get("plan");
      const signature = JSON.stringify(spec);
      const pendingKey = "submission/" + signature;
      if (submission?.signature !== signature) {
        submission = (await db(pendingKey)) ?? {
          signature,
          key: "imitation-" + crypto.randomUUID(),
        };
        await db(pendingKey, submission);
      }
      const created = await invoke("gpu_submit", {
        spec: { ...spec, key: submission.key },
      });
      await db(pendingKey, null);
      state(
        lang("已提交，在训练页查看", "Submitted. View in Training") +
          " · " +
          created.id,
      );
    });
}
