//! A saved goal can be previewed without allocating a training instance.
use crate::{gpu::task_label, tauri};
use leptos::{prelude::*, task::spawn_local};
use serde::Serialize;
use studio_core::{Locale, cloud::TeachingPlan};

#[derive(Clone, Copy)]
pub struct OpenTeaching(pub RwSignal<bool>);

#[derive(Serialize)]
struct Goal {
    goal: String,
}

fn lesson(task: &str, lang: Locale) -> Option<(&'static str, &'static str)> {
    Some(match task {
        "Studio-RollStandWalk-Alpha-v1" => (
            "sequence",
            lang.pick(
                "翻滚、站稳，再朝目标方向走一米。",
                "Roll, regain balance, then walk one metre forward.",
            ),
        ),
        "Mjlab-Roulade-Flat-MicroDuck" => (
            "roll",
            lang.pick("看鸭子能否完成一次翻滚。", "Watch for one complete roll."),
        ),
        "Mjlab-SitStand-Flat-MicroDuck" => (
            "sit",
            lang.pick(
                "看鸭子能否坐下，再恢复站立。",
                "Watch the duck sit and return to standing.",
            ),
        ),
        "Mjlab-Velocity-Flat-MicroDuck" => (
            "walk",
            lang.pick(
                "看鸭子能否保持直立，向前行走。",
                "Watch the duck stay upright while moving forward.",
            ),
        ),
        _ => return None,
    })
}

#[component]
pub fn Teach(
    locale: ReadSignal<Locale>,
    close: Callback<()>,
    configure: Callback<TeachingPlan>,
) -> impl IntoView {
    let goal = RwSignal::new(String::new());
    let plan = RwSignal::new(None::<TeachingPlan>);
    let saved = RwSignal::new(Vec::<TeachingPlan>::new());
    let busy = RwSignal::new(true);
    let laboratory = RwSignal::new(false);
    let preview = RwSignal::new(false);
    let notice = RwSignal::new(String::new());
    spawn_local(async move {
        match tauri::invoke_no_args::<Vec<TeachingPlan>>("gpu_plans").await {
            Ok(items) => {
                saved.try_set(items);
            }
            Err(e) => {
                notice.try_set(e.coded());
            }
        }
        busy.try_set(false);
    });
    let request = move |save: bool| {
        let args = Goal { goal: goal.get() };
        busy.set(true);
        notice.set(String::new());
        spawn_local(async move {
            let command = if save {
                "gpu_save_plan"
            } else {
                "gpu_resolve_plan"
            };
            match tauri::invoke::<TeachingPlan>(command, args).await {
                Ok(item) => {
                    if save {
                        saved.try_update(|items| {
                            items.retain(|p| p.id != item.id);
                            items.insert(0, item.clone());
                        });
                        notice.try_set(locale.get().pick("方案已保存", "Plan saved").into());
                    }
                    plan.try_set(Some(item));
                }
                Err(e) => {
                    notice.try_set(e.coded());
                }
            }
            busy.try_set(false);
        });
    };
    view! {
      <div class="modal-backdrop model-backdrop"><section class="modal-panel train-config teach-dialog" role="dialog" aria-modal="true" aria-labelledby="teach-title">
        <header class="card-head"><h2 id="teach-title">{move||locale.get().pick("教鸭子一个动作","Teach a behavior")}</h2>
           <button class="train-close" disabled=move||busy.get() aria-label=move||locale.get().pick("关闭","Close") on:click=move |_|close.run(())>"×"</button></header>
        <Show when=move||!saved.get().is_empty()><label class="field">{move||locale.get().pick("已保存的方案","Saved plans")}
          <select disabled=move||busy.get() on:change=move|e|{
            preview.set(false);notice.set(String::new());
            let next=saved.get().into_iter().find(|p|p.id==event_target_value(&e));
            goal.set(next.as_ref().map(|p|p.goal.clone()).unwrap_or_default());plan.set(next);
          }><option value="" selected=move||plan.get().is_none()>{move||locale.get().pick("新方案","New plan")}</option>
           {move||saved.get().into_iter().map(|p|{let id=p.id.clone();view!{<option value=p.id selected=move||plan.get().is_some_and(|v|v.id==id)>{p.goal}</option>}}).collect_view()}</select></label></Show>
        <button class="secondary" on:click=move |_|laboratory.set(true)>{move||locale.get().pick("行为评测与示范","Behavior tests and demonstrations")}</button>
        <Show when=move||laboratory.get()><Laboratory locale=locale task=plan.get_untracked().and_then(|p|p.task.and_then(|id|laboratory_task(&id))).unwrap_or("walk") job=None plan=plan.get_untracked().filter(|p|saved.with(|items|items.iter().any(|i|i.id==p.id))).map(|p|p.id) close=Callback::new(move |_|laboratory.set(false))/></Show>
        <label class="field">{move||locale.get().pick("我想让鸭子","I want the duck to")}<input maxlength="500" placeholder=move||locale.get().pick("例如：翻滚、坐下再站起来、向前走","Try: roll forward, sit down then stand up, walk forward") prop:value=move||goal.get() disabled=move||busy.get()
          on:input=move |e|{goal.set(event_target_value(&e));plan.set(None);preview.set(false);notice.set(String::new());}/></label>
        <button class="secondary" disabled=move||goal.get().trim().is_empty()||busy.get() on:click=move |_|request(false)>{move||locale.get().pick("查看方案","Review plan")}</button>
        {move||plan.get().map(|p|{
            let lang=locale.get();
            let details=p.task.as_deref().and_then(|t|lesson(t,lang).map(|(key,hint)|(task_label(lang,t),key,hint)));
            let id=p.id.clone();
            let is_saved=saved.with(|rows|rows.iter().any(|r|r.id==id));
            view!{<section class="teach-summary">
              {match details {
                Some((name,key,hint))=>view!{<h3>{name}</h3><p>{hint}</p><p class="note">{lang.pick("预览使用官方已有策略。","Preview uses an existing official policy.")}</p>
                  <button class="secondary" on:click=move |_|if key=="sequence"{laboratory.set(true)}else{preview.update(|v| *v = !*v)}>{move||if preview.get(){lang.pick("结束预览","End preview")}else{lang.pick("预览已有动作","Preview behavior")}}</button>
                  <Show when=move||preview.get()><iframe class="teach-preview" title=lang.pick("官方动作预览","Official behavior preview") src=format!("official-simulator/index.html?boot=1&teach={key}") allow="autoplay; gamepad"></iframe></Show>
                }.into_any(),
                None=>view!{<h3>{lang.pick("当前目录没有完整匹配的任务","No complete match in this catalog")}</h3><p>{lang.pick("可以保存原目标，或改写为平地行走、坐站或翻滚。","Save your original goal, or try walking, sitting and standing, or rolling on flat terrain.")}</p>}.into_any()
              }}
              <div class="teach-actions"><button class="secondary" disabled=move||busy.get()||is_saved on:click=move |_|request(true)>{lang.pick("保存方案","Save plan")}</button>
                {p.task.is_some().then(||view!{<button class="primary" disabled=move||busy.get()||!is_saved on:click=move |_|if p.task.as_deref()==Some("Studio-RollStandWalk-Alpha-v1"){laboratory.set(true)}else{configure.run(p.clone())}>{lang.pick("配置云训练","Configure cloud training")}</button>})}</div>
            </section>}
        })}
        <p class="note" role="status">{move||notice.get()}</p>
      </section></div>
    }
}

pub(crate) fn laboratory_task(task: &str) -> Option<&'static str> {
    match task {
        "Mjlab-Velocity-Flat-MicroDuck" | "Studio-ImitateWalk-Alpha-v1" => Some("walk"),
        "Mjlab-Roulade-Flat-MicroDuck" => Some("roll"),
        "Mjlab-SitStand-Flat-MicroDuck" => Some("sit"),
        "Studio-RollStandWalk-Alpha-v1" => Some("sequence"),
        _ => None,
    }
}
#[component]
pub fn Laboratory(
    locale: ReadSignal<Locale>,
    task: &'static str,
    job: Option<String>,
    plan: Option<String>,
    close: Callback<()>,
) -> impl IntoView {
    let lang = locale.get_untracked();
    let url = format!(
        "official-simulator/index.html?boot=1&lab={task}&lang={}&job={}&plan={}",
        lang.pick("zh", "en"),
        job.unwrap_or_default(),
        plan.unwrap_or_default()
    );
    view! {<div class="modal-backdrop model-backdrop"><section role="dialog" aria-modal="true" aria-label=lang.pick("行为评测与示范","Behavior tests and demonstrations") class="modal-panel" style="width:min(1150px,95vw);max-width:none;padding:12px">
      <header class="card-head"><h2>{lang.pick("行为评测与示范","Behavior tests and demonstrations")}</h2><button class="train-close" on:click=move |_|close.run(()) aria-label=lang.pick("关闭评测","Close tests")>"×"</button></header>
      <iframe title=lang.pick("官方仿真行为测试","Official behavior tests") style="border:0;width:100%;height:75vh" src=url allow="autoplay; gamepad"></iframe>
    </section></div>}
}
