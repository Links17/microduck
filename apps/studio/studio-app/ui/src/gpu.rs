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

pub(crate) async fn get_job(id: String) -> Result<Job, tauri::UiError> {
    tauri::invoke("gpu_job", Cancel { id }).await
}
pub(crate) async fn companion_policy(id: String) -> Result<ModelRecord, tauri::UiError> {
    tauri::invoke(
        "gpu_import",
        Download {
            id,
            name: "policy.onnx".to_owned(),
        },
    )
    .await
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

pub(crate) fn task_label(locale: Locale, id: &str) -> String {
    match id {
        "Studio-ImitateWalk-Alpha-v1" => {
            return locale
                .pick("示范学习 · 平地行走", "Imitation · walking")
                .to_owned();
        }
        "Studio-RollStandWalk-Alpha-v1" => {
            return locale
                .pick("翻滚、起身、走一米", "Roll, stand and walk one metre")
                .to_owned();
        }
        _ => (),
    }
    let mut parts = id.split('-');
    if parts.next() != Some("Mjlab") {
        return id.to_owned();
    }
    let action = match parts.next() {
        Some("Velocity") => locale.pick("速度跟踪行走", "Velocity tracking"),
        Some("VelStand") => locale.pick("行走与起身", "Walking and standing up"),
        Some("StandUp") => locale.pick("起身", "Stand up"),
        Some("SitStand") => locale.pick("坐下与站起", "Sit and stand"),
        Some("GroundPick") => locale.pick("从地面拾取", "Ground pickup"),
        Some("BallKick") => locale.pick("踢球", "Kick a ball"),
        Some("Roulade") => locale.pick("翻滚", "Roulade"),
        Some("Spin") => locale.pick("转身", "Spin"),
        Some("RollerCrouch") => locale.pick("轮足蹲伏", "Roller crouch"),
        Some("RollerSlope") => locale.pick("轮足坡道", "Roller slope"),
        Some("RollerStandUp") => locale.pick("轮足起身", "Roller stand up"),
        _ => return id.to_owned(),
    };
    let mut label = action.to_owned();
    for qualifier in parts {
        let name = match qualifier {
            "Flat" => locale.pick("平地", "Flat terrain"),
            "Rough" => locale.pick("崎岖地形", "Rough terrain"),
            "Swizzle" => locale.pick("轮足蛇形滑行", "Roller swizzle"),
            "Backlash" => locale.pick("齿隙模型", "Joint backlash"),
            "Rollers" => locale.pick("轮足", "Rollers"),
            "MicroDuck" => continue,
            _ => return id.to_owned(),
        };
        label.push_str(" · ");
        label.push_str(name);
    }
    label
}

pub fn phase_label(locale: Locale, phase: &str) -> &str {
    match phase {
        "queued" => locale.pick("排队中", "Queued"),
        "provisioning" => locale.pick("正在申请 GPU", "Provisioning"),
        "resuming" | "booting" => locale.pick("正在唤醒已有实例", "Starting saved instance"),
        "parked" => locale.pick("实例已关机，可复用", "Instance stopped and reusable"),
        "starting" => locale.pick("正在启动实例", "Starting instance"),
        "loading_image" => locale.pick("正在加载镜像", "Loading image"),
        "preparing" => locale.pick("准备训练环境", "Preparing environment"),
        "training" => locale.pick("训练中", "Training"),
        "saving" => locale.pick("保存模型", "Saving artifacts"),
        "completed" => locale.pick("已完成", "Completed"),
        "failed" => locale.pick("失败", "Failed"),
        "cancelled" => locale.pick("已取消", "Cancelled"),
        "released" => locale.pick("GPU 已释放", "GPU released"),
        "allocated" => locale.pick("GPU 已分配", "GPU allocated"),
        "stopping" => locale.pick("实例正在关机", "Stopping instance"),
        "releasing" => locale.pick("正在释放 GPU", "Releasing GPU"),
        "confirming" => locale.pick("核对实例", "Reconciling allocation"),
        _ => phase,
    }
}

#[component]
pub fn GpuConfigure(
    parent: Option<Job>,
    plan: Option<studio_core::cloud::TeachingPlan>,
    locale: ReadSignal<Locale>,
    close: Callback<()>,
    created: Callback<Job>,
) -> impl IntoView {
    let catalog = RwSignal::new(Catalog {
        tasks: vec![],
        gpus: vec![],
    });
    let planned_task = parent
        .as_ref()
        .map(|j| j.task.clone())
        .or_else(|| plan.as_ref().and_then(|p| p.task.clone()));
    let parent_id = StoredValue::new(parent.as_ref().map(|j| j.id.clone()));
    let demonstration = StoredValue::new(parent.as_ref().and_then(|j| j.demonstration.clone()));
    let env_count = parent.as_ref().map_or(64, |j| j.environments);
    let imitation = demonstration.get_value().is_some();
    let previous_gpu = parent.as_ref().map(|j| j.gpu.clone());
    let from_plan = planned_task.is_some();
    let plan_id = StoredValue::new(plan.as_ref().map(|p| p.id.clone()));
    let task = RwSignal::new(String::new());
    let gpu = RwSignal::new(String::new());
    let iterations = RwSignal::new("100".to_string());
    let envs = RwSignal::new(env_count.to_string());
    let notice = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let key = RwSignal::new(None::<(String, String)>);
    spawn_local(async move {
        match tauri::invoke_no_args::<Catalog>("gpu_catalog").await {
            Ok(mut c) => {
                c.tasks.retain(|task| {
                    !task.starts_with("Studio-") || planned_task.as_ref() == Some(task)
                });
                if let Some(id) = planned_task {
                    if c.tasks.contains(&id) {
                        task.set(id);
                    } else {
                        notice.set(
                            locale
                                .get()
                                .pick(
                                    "此方案已不在当前训练目录中",
                                    "This plan is unavailable in this catalog",
                                )
                                .into(),
                        );
                    }
                }
                gpu.set(
                    previous_gpu
                        .filter(|g| c.gpus.contains(g))
                        .or_else(|| c.gpus.first().cloned())
                        .unwrap_or_default(),
                );
                catalog.set(c);
            }
            Err(e) => notice.set(e.coded()),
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
            parent_job: parent_id.get_value(),
            demonstration: demonstration.get_value(),
            plan_id: plan_id.get_value(),
            key: id,
            task: task.get(),
            gpu: gpu.get(),
            iterations,
            environments,
        };
        spawn_local(async move {
            match tauri::invoke::<Job>("gpu_submit", Submit { spec }).await {
                Ok(job) => {
                    created.run(job);
                }
                Err(e) => notice.set(e.coded()),
            }
            busy.try_set(false);
        });
    };
    view! { <div class="modal-backdrop model-backdrop" on:keydown=move |e:leptos::ev::KeyboardEvent|{if e.key()=="Escape" && !busy.get(){close.run(());}}>
        <section role="dialog" aria-modal="true" aria-labelledby="gpu-title" class="modal-panel train-config train-managed-dialog">
        <header class="card-head"><h2 id="gpu-title">"SenseCraft GPU"</h2><button type="button" class="train-close" aria-label=move||locale.get().pick("关闭","Close") disabled=move||busy.get() on:click=move |_|close.run(())>"×"</button></header>
        <div class="train-managed-fields">
        <label class="field"> {move||locale.get().pick("训练目标","Training objective")}
        <select class="studio-choice" disabled=from_plan on:change=move|e|task.set(event_target_value(&e))><option value="" disabled selected=move||task.get().is_empty()>{move||locale.get().pick("选择要训练的动作","Choose a behavior")}</option>{move||catalog.get().tasks.into_iter().map(|v|{let label=task_label(locale.get(), &v);let id=v.clone();view!{<option value=v selected=move||task.get()==id>{label}</option>}}).collect_view()}</select></label>
        <label class="field">"GPU × 1"<select class="studio-choice" on:change=move|e|gpu.set(event_target_value(&e))>{move||catalog.get().gpus.into_iter().map(|v|{let label=gpu_label(&v).to_owned();let id=v.clone();view!{<option value=v selected=move||gpu.get()==id>{label}</option>}}).collect_view()}</select></label>
        <label class="field">{move||locale.get().pick("迭代次数","Iterations")}<input type="number" min="1" prop:value=move||iterations.get() on:input=move|e|iterations.set(event_target_value(&e)) /></label>
        <label class="field">{move||locale.get().pick("并行环境","Environments")}<input type="number" min="1" disabled=imitation prop:value=move||envs.get() on:input=move|e|envs.set(event_target_value(&e)) /></label>
        </div>
        {from_plan.then(||view!{<p class="note">{move||locale.get().pick("提交后会分配或唤醒付费 GPU。当前没有费用估算。","Submitting allocates or wakes a paid GPU. A cost estimate is currently unavailable.")}</p>})}
        <button class="primary" disabled=move||busy.get()||task.get().is_empty()||gpu.get().is_empty() on:click=submit>{move||locale.get().pick("提交云训练","Submit cloud training")}</button>
        <p class="cloud-error" role="status">{move||notice.get()}</p>
    </section></div>}
}

fn update_message(locale: Locale, message: &str) -> &str {
    match message {
        "Preparing verified training bundle" => {
            locale.pick("正在校验训练包", "Preparing verified training bundle")
        }
        "Installing locked dependencies and checking CUDA" => locale.pick(
            "正在同步训练依赖并检查 CUDA",
            "Installing locked dependencies and checking CUDA",
        ),
        "CUDA verified; launching training" => locale.pick(
            "CUDA 已就绪，正在启动训练",
            "CUDA verified; launching training",
        ),
        "Checkpoint and ONNX verified" => {
            locale.pick("检查点和 ONNX 均已通过校验", "Checkpoint and ONNX verified")
        }
        "Waiting for GPU capacity; retrying the saved instance" => locale.pick(
            "正在等待 GPU 库存，30 秒后重试已有实例",
            "Waiting for GPU capacity; retrying the saved instance",
        ),
        "Saving checkpoint" => locale.pick("正在保存检查点", "Saving checkpoint"),
        _ => message,
    }
}

pub fn status_group(phase: &str) -> &str {
    match phase {
        "queued" | "resuming" | "starting" | "provisioning" | "loading_image" | "preparing" => {
            "starting"
        }
        "training" | "saving" => "running",
        "cancelled" => "stopped",
        other => other,
    }
}

pub fn watch_jobs() -> RwSignal<Vec<Job>> {
    let jobs = RwSignal::new(Vec::new());
    let pending = RwSignal::new(false);
    let poll = move || {
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        spawn_local(async move {
            if let Ok(rows) = tauri::invoke_no_args::<Vec<Job>>("gpu_jobs").await {
                jobs.try_set(rows);
            }
            pending.try_set(false);
        });
    };
    poll();
    let timer = set_interval(poll, Duration::from_secs(4));
    on_cleanup(move || {
        if let Ok(timer) = timer {
            timer.clear()
        }
    });
    jobs
}

#[component]
pub fn GpuDetail(
    locale: ReadSignal<Locale>,
    id: String,
    set_panel: WriteSignal<Panel>,
    resume: Callback<Job>,
) -> impl IntoView {
    let id = StoredValue::new(id);
    let laboratory = RwSignal::new(false);
    let detail = RwSignal::new(None::<Job>);
    let busy = RwSignal::new(false);
    let pending = RwSignal::new(false);
    let notice = RwSignal::new(String::new());
    let handoff = expect_context::<RwSignal<Option<ModelRecord>>>();
    let poll = move || {
        if pending.get_untracked() {
            return;
        }
        pending.set(true);
        let args = Cancel { id: id.get_value() };
        spawn_local(async move {
            match tauri::invoke::<Job>("gpu_job", args).await {
                Ok(row) => {
                    detail.try_set(Some(row));
                }
                Err(e) => {
                    notice.try_set(e.coded());
                }
            }
            pending.try_set(false);
        });
    };
    poll();
    let timer = set_interval(poll, Duration::from_secs(4));
    on_cleanup(move || {
        if let Ok(timer) = timer {
            timer.clear()
        }
    });
    view! { <div class="managed-detail">
      {move ||detail.get().map(|job|{
        let lang=locale.get();
        let mut phase=phase_label(lang,&job.phase).to_owned();
        if job.phase=="loading_image"{phase.push(' ');phase.push_str(&job.message);}
        let group=status_group(&job.phase).to_owned();
        let active=matches!(group.as_str(),"starting"|"running");
        let progress=crate::api::TrainingProgress {
          iteration:Some(job.iteration), total:Some(job.iterations),
          mean_reward:job.samples.last().map(|s|s.reward),
          mean_episode_length:job.samples.last().and_then(|s|s.episode_length),
          eta:job.samples.last().and_then(|s|s.eta.clone())
        };
        let text=crate::copy::catalog(lang).train;
        let imitation=job.demonstration.is_some();
        let facts=if imitation{
            vec![(lang.pick("学习轮数","Epochs"),format!("{} / {}",job.iteration,job.iterations))]
        }else{crate::train::progress_facts(&progress,&text)};
        let curve=job.samples.iter().map(|s|crate::api::CurvePoint{iteration:s.iteration,reward:s.reward}).collect();
        let envs=job.environments;
        let resource=phase_label(lang,&job.resource).to_owned();
        let has_resource=job.resource!="none";
        let pct=100.*f64::from(job.iteration)/f64::from(job.iterations.max(1));
        let eligible=!active && job.artifacts.iter().any(|a|a.name=="checkpoint.pt");
        let lab_task=crate::teach::laboratory_task(&job.task);
        let has_policy=job.artifacts.iter().any(|a|a.name=="policy.onnx");
        let parent=job.parent_job.clone();
        let source=job.clone();
        view!{
          <header class="run-heading"><div><span class="run-source">"SenseCraft GPU"</span>
             <h2>{job.task}</h2><small class="endpoint">{format!("{} · {}",gpu_label(&job.gpu),&job.id[..8])}</small></div>
             <span class="run-state" data-state=group>{phase}</span></header>
          <div class="progress" role="progressbar" aria-label=text.iteration aria-valuenow=job.iteration aria-valuemin="0" aria-valuemax=job.iterations><span style=format!("width:{pct}%")></span></div>
          {crate::widgets::facts(facts)}
          {if imitation{view!{<div class="run-section"><h3>{lang.pick("示范学习","Imitation learning")}</h3><p>{lang.pick("使用独立回合验证动作误差。行为是否达标可在官方仿真中评测。","Action error is measured on a held-out episode. Test the learned behavior in the official simulator.")}</p></div>}.into_any()}else{view!{<div class="run-section"><h3>{lang.pick("平均奖励","Mean reward")}</h3>{crate::train::curve_view(curve,text.curve_waiting)}</div>}.into_any()}}
          <div class="run-section"><h3>{lang.pick("训练环境","Environment")}</h3>
            <p class="endpoint">{format!("{} × 1 · {} {}",gpu_label(&job.gpu),envs,lang.pick("个并行环境","parallel environments"))}</p>
            {has_resource.then(||view!{<p class="note">{resource}</p>})}
            {active.then(||view!{<button class="secondary" disabled=move||busy.get() on:click=move |_|{
              let args=Cancel{id:id.get_value()};busy.set(true);spawn_local(async move{
                match tauri::invoke::<Job>("gpu_cancel",args).await{Ok(row)=>{detail.try_set(Some(row));} Err(e)=>{notice.try_set(e.coded());}}
                busy.try_set(false);
              });
            }>{lang.pick("取消训练","Cancel training")}</button>})}
          </div>
          <div class="run-section">
            {parent.map(|id|view!{<p>{format!("{} · {}",lang.pick("父训练","Parent run"),id)}</p>})}
            {eligible.then(||view!{<button class="secondary" on:click=move |_|resume.run(source.clone())>{lang.pick("从检查点继续训练","Continue from checkpoint")}</button>})}
            {(has_policy && lab_task.is_some()).then(||view!{<button class="secondary" on:click=move |_|laboratory.set(true)>{lang.pick("对比行为评测","Compare behavior")}</button>})}
          </div>
          <div class="run-section"><h3>{lang.pick("训练产物","Artifacts")}</h3>
            {job.artifacts.is_empty().then(||view!{<p class="note">{text.no_checkpoints}</p>})}
            <div class="run-artifacts">{job.artifacts.into_iter().map(|a|{
              let simulate=a.name=="policy.onnx"; let file=a.name.clone();
              view!{<div><strong>{file}</strong><small>{format!("{:.2} MiB",a.size as f64/1048576.)}</small>
                <button class=if simulate {"primary"}else{"secondary"} disabled=move||busy.get() on:click=move |_|{
                  let args=Download{id:id.get_value(),name:a.name.clone()};busy.set(true);spawn_local(async move{
                    match tauri::invoke::<ModelRecord>("gpu_import",args).await {
                      Ok(_) if simulate && lab_task==Some("sequence")=>{laboratory.set(true);}
                      Ok(record) if simulate=>{handoff.set(Some(record));set_panel.set(Panel::Simulate);}
                      Ok(_)=>{notice.try_set(lang.pick("检查点已加入模型库","Checkpoint imported").into());}
                      Err(e)=>{notice.try_set(e.coded());}
                    }busy.try_set(false);
                  });
                }>{if simulate{lang.pick("下载 ONNX 并仿真","Download ONNX and simulate")}else{lang.pick("下载检查点","Download checkpoint")}}</button></div>}
            }).collect_view()}</div>
          </div>
          {(!job.message.is_empty() && job.phase!="loading_image").then(||view!{<div class="run-section"><h3>{lang.pick("最新状态","Latest update")}</h3><p class="note">{update_message(lang,&job.message).to_owned()}</p></div>})}
        }
      })}
      <Show when=move||laboratory.get()>
        <crate::teach::Laboratory locale=locale task=detail.get_untracked().and_then(|j|crate::teach::laboratory_task(&j.task)).unwrap_or("walk") job=Some(id.get_value()) plan=None close=Callback::new(move |_|laboratory.set(false))/>
      </Show>
      <p role="status">{move||notice.get()}</p>
    </div>}
}
