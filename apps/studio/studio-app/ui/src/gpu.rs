//! Managed GPU training; SSH training keeps its own connection and lifecycle.
use crate::{api::ModelRecord, panel::Panel, tauri};
use leptos::{prelude::*, task::spawn_local};
use serde::Serialize;
use std::time::Duration;
use studio_core::{
    Locale,
    cloud::{Catalog, Job, Submission},
};

#[derive(Serialize)]
struct Submit {
    spec: Submission,
}
#[derive(Serialize)]
struct Cancel {
    id: String,
}
#[derive(Serialize)]
struct Download {
    id: String,
    name: String,
}

fn gpu_label(spec: &str) -> &str {
    match spec {
        "v-32g-p" => "RTX 4080 SUPER · 32 GB",
        "v-48g" => "RTX 4090 · 48 GB",
        "v-48g-350w" => "RTX 3090 · 48 GB",
        "4090D" => "RTX 4090 D",
        "5090-p" => "RTX 5090 · 32 GB",
        "h800" => "H800 · 80 GB",
        "pro6000-p" => "RTX PRO 6000 · 96 GB",
        _ => spec,
    }
}

fn phase_label(locale: Locale, phase: &str) -> &str {
    match phase {
        "queued" => locale.pick("排队中", "Queued"),
        "provisioning" => locale.pick("正在申请 GPU", "Provisioning"),
        "preparing" => locale.pick("准备训练环境", "Preparing environment"),
        "training" => locale.pick("训练中", "Training"),
        "saving" => locale.pick("保存模型", "Saving artifacts"),
        "completed" => locale.pick("已完成", "Completed"),
        "failed" => locale.pick("失败", "Failed"),
        "cancelled" => locale.pick("已取消", "Cancelled"),
        "released" => locale.pick("GPU 已释放", "GPU released"),
        "allocated" => locale.pick("GPU 已分配", "GPU allocated"),
        "stopping" | "releasing" => locale.pick("正在释放 GPU", "Releasing GPU"),
        "confirming" => locale.pick("核对实例", "Reconciling allocation"),
        _ => phase,
    }
}

#[component]
pub fn GpuPanel(locale: ReadSignal<Locale>, set_panel: WriteSignal<Panel>) -> impl IntoView {
    let catalog = RwSignal::new(Catalog {
        tasks: vec![],
        gpus: vec![],
    });
    let jobs = RwSignal::new(Vec::<Job>::new());
    let task = RwSignal::new(String::new());
    let gpu = RwSignal::new(String::new());
    let iterations = RwSignal::new("100".to_string());
    let envs = RwSignal::new("64".to_string());
    let notice = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let key = RwSignal::new(None::<(String, String)>);
    let handoff = expect_context::<RwSignal<Option<ModelRecord>>>();
    spawn_local(async move {
        match tauri::invoke_no_args::<Catalog>("gpu_catalog").await {
            Ok(c) => {
                task.set(c.tasks.first().cloned().unwrap_or_default());
                gpu.set(c.gpus.first().cloned().unwrap_or_default());
                catalog.set(c);
            }
            Err(e) => notice.set(e.coded()),
        }
    });
    let pending = RwSignal::new(false);
    let refresh = move || {
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        spawn_local(async move {
            match tauri::invoke_no_args::<Vec<Job>>("gpu_jobs").await {
                Ok(rows) => {
                    jobs.try_set(rows);
                }
                Err(e) => {
                    notice.try_set(e.coded());
                }
            }
            pending.try_set(false);
        });
    };
    refresh();
    let timer = set_interval(refresh, Duration::from_secs(4));
    on_cleanup(move || {
        if let Ok(timer) = &timer {
            timer.clear()
        }
    });
    let submit = move |_| {
        let (Ok(iterations), Ok(environments)) =
            (iterations.get().parse::<u32>(), envs.get().parse::<u32>())
        else {
            notice.set(
                locale
                    .get()
                    .pick("请输入正整数", "Enter positive integers")
                    .into(),
            );
            return;
        };
        let signature = format!("{}:{}:{iterations}:{environments}", task.get(), gpu.get());
        let id = key
            .get()
            .filter(|(s, _)| *s == signature)
            .map(|(_, id)| id)
            .unwrap_or_else(|| {
                format!("studio-{}-{}", js_sys::Date::now(), js_sys::Math::random())
            });
        key.set(Some((signature, id.clone())));
        busy.set(true);
        let spec = Submission {
            key: id,
            task: task.get(),
            gpu: gpu.get(),
            iterations,
            environments,
        };
        spawn_local(async move {
            match tauri::invoke::<Job>("gpu_submit", Submit { spec }).await {
                Ok(_) => {
                    key.set(None);
                    notice.set(String::new());
                    refresh();
                }
                Err(e) => notice.set(e.coded()),
            }
            busy.set(false);
        });
    };
    view! { <section class="card">
        <h2>"SenseCraft GPU"</h2>
        <div class="form-grid">
        <label class="field"> {move||locale.get().pick("训练任务","Training task")}
        <select on:change=move|e|task.set(event_target_value(&e))>{move||catalog.get().tasks.into_iter().map(|v|view!{<option>{v}</option>}).collect_view()}</select></label>
        <label class="field">"GPU × 1"<select on:change=move|e|gpu.set(event_target_value(&e))>{move||catalog.get().gpus.into_iter().map(|v|{let label=gpu_label(&v).to_owned();view!{<option value=v>{label}</option>}}).collect_view()}</select></label>
        <label class="field">{move||locale.get().pick("迭代次数","Iterations")}<input type="number" min="1" prop:value=move||iterations.get() on:input=move|e|iterations.set(event_target_value(&e)) /></label>
        <label class="field">{move||locale.get().pick("并行环境","Environments")}<input type="number" min="1" prop:value=move||envs.get() on:input=move|e|envs.set(event_target_value(&e)) /></label>
        </div>
        <button class="primary" disabled=move||busy.get()||task.get().is_empty()||gpu.get().is_empty() on:click=submit>{move||locale.get().pick("提交云训练","Submit cloud training")}</button>
        <p role="status">{move||notice.get()}</p>
        {move||jobs.get().into_iter().map(|job|{
            let mut status=format!("{} · {} · {}/{}",gpu_label(&job.gpu),phase_label(locale.get(),&job.phase),job.iteration,job.iterations);
            if job.resource!="none" { status.push_str(" · ");status.push_str(phase_label(locale.get(),&job.resource)); }
            let cancel_id=job.id.clone();
            let active=!matches!(job.phase.as_str(),"failed"|"cancelled"|"completed");
            let id=job.id;
            view!{<article class="card"><strong>{job.task}</strong><p>{status}</p><small>{job.message}</small>
              {active.then(||view!{<button class="secondary" disabled=move||busy.get() on:click=move |_|{
                  let args=Cancel{id:cancel_id.clone()}; busy.set(true);
                  spawn_local(async move {
                    match tauri::invoke::<Job>("gpu_cancel",args).await {
                      Ok(_)=>refresh(), Err(e)=>{notice.try_set(e.coded());}
                    }
                    busy.try_set(false);
                  });
              }>{move||locale.get().pick("取消训练","Cancel training")}</button>})}
              {job.artifacts.into_iter().map(|a|{
                let id=id.clone();let simulate=a.name=="policy.onnx";
                view!{<button class="secondary" disabled=move||busy.get() on:click=move |_|{
                    let args=Download{id:id.clone(),name:a.name.clone()};busy.set(true);
                    spawn_local(async move{
                        match tauri::invoke::<ModelRecord>("gpu_import",args).await{
                            Ok(record) if simulate=>{handoff.set(Some(record));set_panel.set(Panel::Simulate);}
                            Ok(_)=>notice.set(locale.get().pick("检查点已加入模型库","Checkpoint imported").into()),
                            Err(e)=>notice.set(e.coded())
                        }
                        busy.try_set(false);
                    });
                }>{move||if simulate {locale.get().pick("下载 ONNX 并仿真","Download ONNX and simulate")}else{locale.get().pick("下载检查点","Download checkpoint")}}</button>}
              }).collect_view()}
            </article>}
        }).collect_view()}
    </section>}
}
