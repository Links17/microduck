//! The Train panel: start a run, follow its reward curve and checkpoints, and
//! read back what previous runs produced.
//!
//! The panel never talks to `uv` or `ssh`: `studio-runtime` owns the command and
//! the log format, and `src-tauri` owns where jobs are stored. Here a request is
//! assembled from typed fields and the poll reads the same status the command
//! layer would show.

use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    self, CurvePoint, JobView, TrainingPhase, TrainingProgress, TrainingRecord, TrainingRequest,
    TrainingResume, TrainingStatus, TrainingTarget,
};
use crate::copy::{TrainText, catalog};
use crate::panel::Panel;
use crate::widgets::facts;

fn phase_label(phase: TrainingPhase, text: &TrainText) -> &'static str {
    match phase {
        TrainingPhase::Running => text.running,
        TrainingPhase::Stopped => text.stopped,
        TrainingPhase::Completed => text.completed,
        TrainingPhase::Failed => text.failed,
        TrainingPhase::Interrupted => text.interrupted,
    }
}

fn target_of(remote: bool, uv: &str, root: &str, host: &str) -> TrainingTarget {
    if remote {
        TrainingTarget::Ssh {
            host: host.trim().to_owned(),
            root: root.trim().to_owned(),
        }
    } else {
        let uv = uv.trim();
        TrainingTarget::Local {
            uv: if uv.is_empty() {
                "uv".to_owned()
            } else {
                uv.to_owned()
            },
            root: root.trim().to_owned(),
        }
    }
}

/// Map `(iteration, reward)` onto a 100×100 viewBox with a two-point margin.
fn curve_polyline(points: &[CurvePoint]) -> String {
    if points.len() < 2 {
        return String::new();
    }
    let first = points[0].iteration;
    let last = points[points.len() - 1].iteration;
    let mut min_reward = f64::INFINITY;
    let mut max_reward = f64::NEG_INFINITY;
    for point in points {
        min_reward = min_reward.min(point.reward);
        max_reward = max_reward.max(point.reward);
    }
    let span_iteration = (last - first).max(1) as f64;
    let span_reward = (max_reward - min_reward).max(1e-9);
    points
        .iter()
        .map(|point| {
            let x = 2.0 + (point.iteration - first) as f64 / span_iteration * 96.0;
            let y = 98.0 - (point.reward - min_reward) / span_reward * 96.0;
            format!("{x:.2},{y:.2}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn curve_view(points: Vec<CurvePoint>, waiting: &'static str) -> AnyView {
    if points.len() < 2 {
        return view! { <p class="note">{waiting}</p> }.into_any();
    }
    let polyline = curve_polyline(&points);
    let first = points[0].iteration;
    let last = points[points.len() - 1].iteration;
    let low = points
        .iter()
        .map(|p| p.reward)
        .reduce(f64::min)
        .unwrap_or_default();
    let high = points
        .iter()
        .map(|p| p.reward)
        .reduce(f64::max)
        .unwrap_or_default();
    view! {
        <figure class="run-chart">
        <div class="chart-range"><span>{format!("{high:.2}")}</span><span>{format!("{low:.2}")}</span></div>
        <svg class="curve" preserveAspectRatio="none" viewBox="0 0 100 100" role="img" aria-label="reward curve">
            <polyline
                points=polyline
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                vector-effect="non-scaling-stroke"
            ></polyline>
        </svg><figcaption><span>{first}</span><span>{last}</span></figcaption></figure>
    }
    .into_any()
}

pub(super) fn progress_facts(
    progress: &TrainingProgress,
    text: &TrainText,
) -> Vec<(&'static str, String)> {
    let iteration = match (progress.iteration, progress.total) {
        (Some(done), Some(total)) => format!("{done} / {total}"),
        (Some(done), None) => done.to_string(),
        _ => "—".to_owned(),
    };
    let reward = progress
        .mean_reward
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "—".to_owned());
    let length = progress
        .mean_episode_length
        .map(|value| format!("{value:.1}"))
        .unwrap_or_else(|| "—".to_owned());
    vec![
        (text.iteration, iteration),
        (text.reward, reward),
        (text.episode_length, length),
        (
            text.eta,
            progress.eta.clone().unwrap_or_else(|| "—".to_owned()),
        ),
    ]
}

fn percent(progress: &TrainingProgress) -> f64 {
    match (progress.iteration, progress.total) {
        (Some(done), Some(total)) if total > 0 => {
            (f64::from(done) / f64::from(total) * 100.0).clamp(0.0, 100.0)
        }
        _ => 0.0,
    }
}

fn log_view(logs: Vec<String>, empty: &'static str) -> AnyView {
    if logs.is_empty() {
        return view! { <p class="note">{empty}</p> }.into_any();
    }
    let mut lines = logs;
    if lines.len() > 200 {
        lines.drain(..lines.len() - 200);
    }
    view! { <pre class="logs">{lines.join("\n")}</pre> }.into_any()
}

fn checkpoints_view(
    checkpoints: Vec<u32>,
    record: &TrainingRecord,
    text: &TrainText,
    busy: RwSignal<bool>,
    feedback: RwSignal<Option<String>>,
) -> AnyView {
    if checkpoints.is_empty() {
        return view! { <p class="note">{text.no_checkpoints}</p> }.into_any();
    }
    view! {
        <div class="chips">
            {checkpoints
                .into_iter()
                .map(|iteration| {
                    let name = format!("model_{iteration}.pt");
                    let id = record.id.clone();
                    let saved = text.saved_checkpoint;
                    view! { <button type="button" class="chip" disabled=move || busy.get() on:click=move |_| {
                        let id = id.clone();
                        busy.set(true);
                        feedback.set(None);
                        spawn_local(async move {
                            let message = match api::training_import_checkpoint(id, iteration).await {
                                Ok(model) => format!("{saved} · {}", model.name),
                                Err(error) => error.coded(),
                            };
                            feedback.set(Some(message));
                            busy.set(false);
                        });
                    }>{name}" · "{text.import_checkpoint}</button> }.into_any()
                })
                .collect_view()}
        </div>
    }
    .into_any()
}

#[component]
pub fn TrainPanel(locale: ReadSignal<Locale>, set_panel: WriteSignal<Panel>) -> impl IntoView {
    let gpu_jobs = crate::gpu::watch_jobs();
    let gpu_selected = RwSignal::new(None::<String>);
    let manual_selection = RwSignal::new(false);
    let copy = Memo::new(move |_| catalog(locale.get()).train);
    let open_teaching = expect_context::<crate::teach::OpenTeaching>();
    let from_sim = open_teaching.0.get_untracked();
    open_teaching.0.set(false);
    let (dialog, set_dialog) = signal(from_sim.then_some(TrainDialog::Teach));
    let parent = RwSignal::new(None::<studio_core::cloud::Job>);
    let teaching_plan = RwSignal::new(None::<studio_core::cloud::TeachingPlan>);
    let (query, set_query) = signal(String::new());
    let (filter, set_filter) = signal(String::new());
    let (selected_id, set_selected_id) = signal(None::<String>);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Train.index()]);

    let importing = RwSignal::new(false);
    let feedback = RwSignal::new(None::<String>);
    let (remote, set_remote) = signal(false);
    let (root, set_root) = signal(String::new());
    let (host, set_host) = signal(String::new());
    let (uv, set_uv) = signal(String::new());
    let (tasks, set_tasks) = signal(Vec::<String>::new());
    let (task, set_task) = signal(String::new());
    let (iterations, set_iterations) = signal("300".to_owned());
    let (num_envs, set_num_envs) = signal("1".to_owned());
    let (seed, set_seed) = signal("42".to_owned());
    let (save_interval, set_save_interval) = signal("50".to_owned());
    let (resume_run, set_resume_run) = signal(String::new());
    let (resume_checkpoint, set_resume_checkpoint) = signal(String::new());
    let (status, set_status) = signal(Option::<TrainingStatus>::None);
    let (history, set_history) = signal(Vec::<TrainingRecord>::new());
    let (details, set_details) = signal(Option::<JobView>::None);
    let (checkpoints, set_checkpoints) = signal(Vec::<u32>::new());
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let read_tasks = move || {
        if busy.get() {
            return;
        }
        set_error.set(None);
        let target = target_of(remote.get(), &uv.get(), &root.get(), &host.get());
        spawn_local(async move {
            let result = api::training_tasks(target.clone()).await;
            if target
                != target_of(
                    remote.get_untracked(),
                    &uv.get_untracked(),
                    &root.get_untracked(),
                    &host.get_untracked(),
                )
                || dialog.get_untracked() != Some(TrainDialog::Configure)
            {
                return;
            }
            match result {
                Ok(list) => {
                    if (task.get().is_empty() || !list.contains(&task.get()))
                        && let Some(first) = list.first()
                    {
                        set_task.set(first.clone());
                    }
                    set_tasks.set(list);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let (library_path, set_library_path) = signal(None::<String>);
    let starting_model = crate::panel::take_model();
    if let Some((model, id)) = starting_model.as_ref().and_then(|m| {
        studio_core::cloud::origin_job(m.source.as_deref()).map(|id| (m.clone(), id.to_string()))
    }) {
        spawn_local(async move {
            match crate::gpu::get_job(id).await {
                Ok(job)
                    if job
                        .artifacts
                        .iter()
                        .any(|a| a.name == "checkpoint.pt" && a.sha == model.sha256) =>
                {
                    manual_selection.set(true);
                    gpu_selected.set(Some(job.id.clone()));
                    parent.set(Some(job));
                    set_dialog.set(Some(TrainDialog::Managed));
                }
                Ok(_) => set_error.set(Some(
                    locale
                        .get()
                        .pick("此模型没有匹配的云检查点", "No matching cloud checkpoint")
                        .to_owned(),
                )),
                Err(e) => set_error.set(Some(e.coded())),
            }
        });
    } else if let Some(model) = starting_model {
        set_dialog.set(Some(TrainDialog::Configure));
        if let Some(id) = model.task {
            set_tasks.set(vec![id.clone()]);
            set_task.set(id);
        }
        spawn_local(async move {
            match api::model_path(model.id).await {
                Ok(path) => {
                    set_library_path.set(Some(path.clone()));
                    set_resume_checkpoint.set(path);
                }
                Err(e) => set_error.set(Some(e.coded())),
            }
            if let Ok(defaults) = api::viewer_defaults().await
                && let Some(project) = defaults.project
            {
                set_root.set(project);
                read_tasks();
            }
        });
    }
    let open_details = move |id: String| {
        gpu_selected.set(None);
        set_selected_id.set(Some(id.clone()));
        set_details.set(None);
        spawn_local(async move {
            match api::training_job(id.clone()).await {
                Ok(view) if selected_id.get_untracked().as_ref() == Some(&id) => {
                    set_details.set(Some(view))
                }
                Err(e) if selected_id.get_untracked().as_ref() == Some(&id) => {
                    set_error.set(Some(e.coded()))
                }
                _ => (),
            }
        });
    };
    let load_history = move || {
        spawn_local(async move {
            if let Ok(records) = api::training_history().await {
                set_history.set(records);
            }
        });
    };
    load_history();

    Effect::new(move |_| {
        if manual_selection.get() {
            return;
        }
        let local = history.with(|rows| rows.first().map(|r| (r.started_at, r.id.clone())));
        let cloud = gpu_jobs.with(|rows| rows.first().map(|r| (r.created_ms, r.id.clone())));
        if let Some((time, id)) = cloud
            && local.as_ref().is_none_or(|(t, _)| time >= *t)
        {
            if gpu_selected.get_untracked().as_ref() != Some(&id) {
                gpu_selected.set(Some(id));
                set_selected_id.set(None);
                set_details.set(None);
            }
        } else if let Some((_, id)) = local
            && selected_id.get_untracked().as_ref() != Some(&id)
        {
            open_details(id);
        }
    });

    let poll = set_interval(
        move || {
            if busy.get() {
                return;
            }
            spawn_local(async move {
                if let Ok(next) = api::training_status().await
                    && next.view.is_some()
                {
                    if let Some(v) = &next.view
                        && history.with_untracked(|rows| {
                            rows.iter()
                                .find(|r| r.id == v.record.id)
                                .is_none_or(|r| r.phase != v.record.phase)
                        })
                    {
                        load_history();
                        if !next.running
                            && selected_id.get_untracked().as_ref() == Some(&v.record.id)
                        {
                            open_details(v.record.id.clone());
                        }
                    }
                    set_status.set(Some(next));
                }
            });
        },
        Duration::from_millis(1_000),
    );
    on_cleanup(move || {
        if let Ok(handle) = &poll {
            handle.clear();
        }
    });

    let start = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        let parsed = (
            iterations.get().trim().parse::<u32>(),
            num_envs.get().trim().parse::<u32>(),
            seed.get().trim().parse::<u64>(),
            save_interval.get().trim().parse::<u32>(),
        );
        let (Ok(iterations), Ok(num_envs), Ok(seed), Ok(save_interval)) = parsed else {
            set_error.set(Some(copy.get().invalid.to_owned()));
            return;
        };
        let (run, checkpoint) = (
            resume_run.get().trim().to_owned(),
            resume_checkpoint.get().trim().to_owned(),
        );
        let resume = match (run.is_empty(), checkpoint.is_empty()) {
            (true, true) => None,
            (false, false) => Some(TrainingResume::Run { run, checkpoint }),
            (true, false) if remote.get() && library_path.get().as_deref() == Some(&checkpoint) => {
                Some(TrainingResume::Upload {
                    local_file: checkpoint,
                })
            }
            (true, false) => Some(TrainingResume::File { path: checkpoint }),
            _ => {
                set_error.set(Some(copy.get().resume_hint.to_owned()));
                return;
            }
        };
        let request = TrainingRequest {
            target: target_of(remote.get(), &uv.get(), &root.get(), &host.get()),
            task: task.get(),
            iterations,
            num_envs,
            seed,
            save_interval,
            resume,
        };
        set_busy.set(true);
        spawn_local(async move {
            match api::training_start(request).await {
                Ok(view) => {
                    manual_selection.set(true);
                    gpu_selected.set(None);
                    set_selected_id.set(Some(view.record.id.clone()));
                    set_dialog.set(None);
                    set_status.set(Some(TrainingStatus {
                        running: true,
                        view: Some(view),
                    }));
                    set_checkpoints.set(Vec::new());
                    set_details.set(None);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            if let Ok(records) = api::training_history().await {
                set_history.set(records);
            }
            set_busy.set(false);
        });
    };

    let stop = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        set_busy.set(true);
        spawn_local(async move {
            match api::training_stop().await {
                Ok(view) => {
                    if let Some(view) = view {
                        open_details(view.record.id.clone());
                        set_status.set(Some(TrainingStatus {
                            running: false,
                            view: Some(view),
                        }));
                    }
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            if let Ok(records) = api::training_history().await {
                set_history.set(records);
            }
            set_busy.set(false);
        });
    };

    let refresh_checkpoints = move |_| {
        spawn_local(async move {
            match api::training_checkpoints().await {
                Ok(list) => set_checkpoints.set(list),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let (address, set_address) = signal(String::new());
    let (port, set_port) = signal("22".to_owned());
    let (user, set_user) = signal(String::new());
    let (password, set_password) = signal(String::new());
    let (remember, set_remember) = signal(true);
    let close = move || {
        set_dialog.set(None);
        set_password.set(String::new());
        set_error.set(None);
    };
    let local = move || {
        set_remote.set(false);
        set_num_envs.set("1".to_owned());
        set_tasks.set(Vec::new());
        set_task.set(String::new());
        set_error.set(None);
        set_password.set(String::new());
        set_dialog.set(Some(TrainDialog::Configure));
        spawn_local(async move {
            if let Ok(defaults) = api::viewer_defaults().await
                && let Some(project) = defaults.project
                && !remote.get_untracked()
            {
                set_root.set(project);
                read_tasks();
            }
        });
    };
    let escape = move |event: leptos::ev::KeyboardEvent| {
        if event.key() == "Escape" && !busy.get_untracked() {
            close();
        }
    };
    let connect = move || {
        if busy.get_untracked() {
            return;
        }
        if address.get().trim().is_empty() || user.get().trim().is_empty() {
            set_error.set(Some(
                locale
                    .get()
                    .pick(
                        "请填写服务器地址、用户名和密码。",
                        "Enter the server address, username and password.",
                    )
                    .into(),
            ));
            return;
        }
        let Some(port) = port.get().parse::<u16>().ok().filter(|p| *p > 0) else {
            set_error.set(Some(
                locale
                    .get()
                    .pick("SSH 端口无效。", "Invalid SSH port.")
                    .into(),
            ));
            return;
        };
        set_error.set(None);
        set_busy.set(true);
        let request = api::CloudConnection {
            address: address.get(),
            port,
            user: user.get(),
            password: password.get(),
            remember: remember.get(),
        };
        spawn_local(async move {
            match api::training_connect(request).await {
                Ok(endpoint) => {
                    set_host.set(endpoint);
                    set_remote.set(true);
                    set_num_envs.set("4096".to_owned());
                    set_root.set(String::new());
                    if library_path.get_untracked().is_none() {
                        set_task.set(String::new());
                        set_tasks.set(vec![]);
                    }
                    set_password.set(String::new());
                    set_dialog.set(Some(TrainDialog::Configure));
                }
                Err(e) => set_error.set(Some(e.coded())),
            }
            set_busy.set(false);
        });
    };
    view! {
        <section class="panel models-panel training-panel">
            <div class="model-toolbar"><h1>{move || sheet.get().name}</h1>
              <button class="secondary" on:click=move |_|set_dialog.set(Some(TrainDialog::Teach))>{move||locale.get().pick("教鸭子一个动作","Teach a behavior")}</button>
              <button class="primary" on:click=move |_|{parent.set(None);teaching_plan.set(None);set_error.set(None);set_resume_run.set(String::new());set_resume_checkpoint.set(String::new());set_library_path.set(None);set_dialog.set(Some(TrainDialog::Choose));}><span aria-hidden="true">"＋"</span>{move || locale.get().pick("新建训练","New training")}</button>
            </div>
            <div class="model-columns">
              <aside class="card model-sidebar train-sidebar">
               <strong>{move || locale.get().pick("训练任务","Training tasks")}</strong>
               <label class="field model-search"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/></svg>
                <input aria-label=move || locale.get().pick("搜索训练任务","Search training tasks") placeholder=move || locale.get().pick("搜索训练任务","Search training tasks") on:input=move |ev|set_query.set(event_target_value(&ev)) /></label>
               <select class="studio-choice" aria-label=move || locale.get().pick("任务状态","Task status") on:change=move |ev|set_filter.set(event_target_value(&ev))>
                {FILTERS.into_iter().map(|(key,zh,en)|view!{<option value=key>{move ||locale.get().pick(zh,en)}</option>}).collect_view()}
               </select>
               {move ||{
                let needle=query.get().trim().to_lowercase();let state=filter.get();
                let lang=locale.get();
                let mut rows:Vec<_>=history.get().into_iter().filter(|r| matches_filter(r.phase,&state)).map(|r|{
                    let source=match r.target {TrainingTarget::Local{..}=>lang.pick("本机","Local"),TrainingTarget::Ssh{..}=>"SSH"};
                    (r.started_at,r.id,r.task,r.run_name,source,phase_label(r.phase,&copy.get()).to_owned(),false)
                }).collect();
                rows.extend(gpu_jobs.get().into_iter().filter(|r|{
                    let group=crate::gpu::status_group(&r.phase);
                    state.is_empty() || group==state || (state=="history" && !matches!(group,"starting"|"running"))
                      || (state=="stopping" && matches!(r.resource.as_str(),"stopping"|"releasing"))
                      || (state=="checking" && r.resource=="confirming")
                }).map(|r|(r.created_ms,r.id,r.task,r.gpu,"SenseCraft GPU",crate::gpu::phase_label(lang,&r.phase).to_owned(),true)));
                rows.retain(|(_,id,task,name,source,_,_)|[id.as_str(),task.as_str(),name.as_str(),*source].iter().any(|v|v.to_lowercase().contains(&needle)));
                rows.sort_by_key(|r|std::cmp::Reverse(r.0));
                if rows.is_empty(){return view!{<p class="model-list-empty">{lang.pick("没有匹配的任务","No matching tasks")}</p>}.into_any();}
                view!{<ul class="history">{rows.into_iter().map(|(started,id,task,_,source,phase,managed)|{
                  let active=id.clone();let date=js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(started as f64));let stamp=format!("{:02}/{:02} {:02}:{:02}",date.get_month()+1,date.get_date(),date.get_hours(),date.get_minutes());
                  view!{<li class="history-row"><button class="model-row run-row"
                    class:active=move || (if managed {gpu_selected.get()}else{selected_id.get()}).as_ref()==Some(&active)
                    on:click=move |_|{manual_selection.set(true); if managed {set_selected_id.set(None);set_details.set(None);gpu_selected.set(Some(id.clone()));}else{open_details(id.clone());}}>
                    <small class="run-row-meta">{source}<span>{stamp}</span></small><strong>{task}</strong><small>{phase}</small>
                  </button></li>}
                }).collect_view()}</ul>}.into_any()
               }}
              </aside>
              <article class="train-detail">
                {move || feedback.get().map(|message|view!{<p role="status">{message}</p>})}
                {move || dialog.get().is_none().then(||error.get()).flatten().map(|e|view!{<p role="alert" class="error-banner">{e}</p>})}
                    {move || if let Some(id)=gpu_selected.get() {view!{<crate::gpu::GpuDetail locale=locale id=id set_panel=set_panel resume=Callback::new(move|job|{teaching_plan.set(None);parent.set(Some(job));set_dialog.set(Some(TrainDialog::Managed));})/>}.into_any()} else { match status.get().and_then(|s|s.view).filter(|v|Some(&v.record.id)==selected_id.get().as_ref() && v.record.phase==TrainingPhase::Running).map(|v|JobView{record:v.record,progress:v.progress,curve:v.curve,logs:v.logs,checkpoints:checkpoints.get()}).or_else(||details.get()) {
                        Some(view) => {
                            let text = copy.get();
                            let JobView {
                                record,
                                progress,
                                curve,
                                checkpoints,
                                logs,
                            } = view;
                            let width = format!("{:.1}%", percent(&progress));
                            view! {
                                <header class="run-heading"><div><span class="run-source">{match record.target {TrainingTarget::Local{..}=>locale.get().pick("本机训练","Local training"),TrainingTarget::Ssh{..}=>"SSH"}}</span>
                                  <h2>{record.task.clone()}</h2><small class="endpoint">{record.run_name.clone()}</small></div>
                                  <span class="run-state" data-state=match record.phase {TrainingPhase::Running=>"running",TrainingPhase::Failed=>"failed",_=>"finished"}>{phase_label(record.phase,&text)}</span></header>
                                <div class="progress" role="progressbar" aria-label=text.iteration aria-valuemin="0" aria-valuenow=progress.iteration.unwrap_or(0) aria-valuemax=record.iterations>
                                    <span style=format!("width: {width}")></span>
                                </div>
                                {facts(progress_facts(&progress, &text))}
                                {curve_view(curve, text.curve_waiting)}
                                <div class="card-head">
                                    <h2>{text.checkpoints}</h2>
                                    {(record.phase==TrainingPhase::Running).then(||view!{<button class="ghost" on:click=refresh_checkpoints>{text.refresh}</button><button class="secondary" on:click=stop>{text.stop}</button>})}
                                </div>
                                {checkpoints_view(checkpoints, &record, &text, importing, feedback)}
                                <div class="card-head">
                                    <h2>{text.logs}</h2>
                                </div>
                                {log_view(logs, text.no_logs)}
                            }.into_any()
                        }
                        None => view! {
                            <div class="model-empty">{crate::app::panel_icon(Panel::Train)}<strong>{move || locale.get().pick("暂无训练任务","No training tasks")}</strong><p>{move || locale.get().pick("新建训练后可在这里查看进度和检查点。","Create a training task to view its progress and checkpoints here.")}</p></div>
                        }.into_any(),
                    }}}
              </article>
            </div>
            <Show when=move || dialog.get()==Some(TrainDialog::Choose)>
              <div class="modal-backdrop model-backdrop"><section class="modal-panel cloud-dialog train-choose" role="dialog" aria-modal="true" aria-labelledby="train-choice" on:keydown=escape>
                <header><h2 id="train-choice">{move||locale.get().pick("选择训练环境","Choose a training environment")}</h2><button type="button" class="train-close" aria-label=move||locale.get().pick("关闭","Close") on:click=move |_|close()>"×"</button></header>
                <button class="train-provider" on:click=move |_|set_dialog.set(Some(TrainDialog::Managed))><strong>"SenseCraft GPU"</strong><small>{move||locale.get().pick("选择单卡，在云端训练并取回模型","Train on a managed GPU and download the model")}</small></button>
                <button class="train-provider" on:click=move |_|set_dialog.set(Some(TrainDialog::Cloud))><strong>{move||locale.get().pick("SSH 服务器","SSH server")}</strong><small>{move||locale.get().pick("连接自己的训练服务器","Connect to your own training server")}</small></button>
                <button class="train-provider" on:click=move |_|local()><strong>{move||locale.get().pick("本机训练","Train locally")}</strong><small>{move||locale.get().pick("使用本地 Python 环境","Use a local Python environment")}</small></button>
              </section></div>
            </Show>
            <Show when=move||dialog.get()==Some(TrainDialog::Teach)>
              <crate::teach::Teach locale=locale close=Callback::new(move |_|close()) configure=Callback::new(move |plan|{parent.set(None);teaching_plan.set(Some(plan));set_dialog.set(Some(TrainDialog::Managed));})/>
            </Show>
            <Show when=move||dialog.get()==Some(TrainDialog::Managed)>
              <crate::gpu::GpuConfigure parent=parent.get_untracked() plan=teaching_plan.get_untracked() locale=locale close=Callback::new(move |_|close()) created=Callback::new(move |job:studio_core::cloud::Job|{
                manual_selection.set(true);set_selected_id.set(None);set_details.set(None);gpu_selected.set(Some(job.id.clone()));
                gpu_jobs.update(|rows|{rows.retain(|r|r.id!=job.id);rows.insert(0,job);});
                close();
              }) />
            </Show>
            <Show when=move || dialog.get()==Some(TrainDialog::Cloud)>
             <div class="modal-backdrop model-backdrop"><form role="dialog" aria-modal="true" class="modal-panel cloud-dialog" on:keydown=escape on:submit=move |ev:leptos::ev::SubmitEvent|{ev.prevent_default();connect();}>
              <header><h2>{move || locale.get().pick("连接云服务器","Connect to cloud server")}</h2><button type="button" class="train-close" aria-label=move ||locale.get().pick("取消","Cancel") disabled=move ||busy.get() on:click=move |_|close()>"×"</button></header>
              <label>{move ||locale.get().pick("服务器地址","Server address")}<input autofocus placeholder=move ||locale.get().pick("主机名或 IP 地址","Hostname or IP address") prop:value=move ||address.get() on:input=move |ev|set_address.set(event_target_value(&ev))/></label>
              <label>{move ||locale.get().pick("SSH 端口","SSH port")}<input inputmode="numeric" prop:value=move ||port.get() on:input=move |ev|set_port.set(event_target_value(&ev))/></label>
              <label>{move ||locale.get().pick("用户名","Username")}<input autocomplete="username" prop:value=move ||user.get() on:input=move |ev|set_user.set(event_target_value(&ev))/></label>
              <label>{move ||locale.get().pick("密码","Password")}<input type="password" autocomplete="current-password" prop:value=move ||password.get() on:input=move |ev|set_password.set(event_target_value(&ev))/></label>
              <div class="cloud-options"><label><input type="checkbox" prop:checked=move ||remember.get() on:change=move |ev|set_remember.set(event_target_checked(&ev))/>{move ||locale.get().pick("记住密码","Remember password")}</label><button type="button" disabled=move ||busy.get() on:click=move |_|local()>{move ||locale.get().pick("本机训练","Train locally")}</button></div>
              <div class="cloud-error" role="alert">{move ||error.get()}</div>
              <footer><button type="button" class="ghost" disabled=move ||busy.get() on:click=move |_|close()>{move ||locale.get().pick("取消","Cancel")}</button><button class="primary" type="submit" disabled=move ||busy.get()>{move ||if busy.get(){locale.get().pick("连接中…","Connecting…")}else{locale.get().pick("连接","Connect")}}</button></footer>
             </form></div>
            </Show>
            <Show when=move ||dialog.get()==Some(TrainDialog::Configure)><div class="modal-backdrop model-backdrop"><div role="dialog" aria-modal="true" class="modal-panel model-dialog train-config" on:keydown=escape><form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    start(());
                }>
                    <div class="card-head">
                        <h2>{move || locale.get().pick("新建训练","New training")}</h2>
                        {move || (!remote.get() && library_path.get().is_some()).then(|| view! {
                            <button type="button" class="ghost" on:click=move |_|{set_error.set(None);set_dialog.set(Some(TrainDialog::Cloud));}>{move ||locale.get().pick("云端续训","Resume on cloud server")}</button>
                        })}
                        <button type="button" class="train-close" disabled=move ||busy.get() aria-label=move || locale.get().pick("取消","Cancel") on:click=move |_|close()>"×"</button>
                    </div>
                    <div class="fields train-fields">
                        <label class="field">
                            <span>{move || copy.get().root}</span>
                            <input
                                type="text"
                                prop:value=move || root.get()
                                placeholder=move || copy.get().root_hint
                                on:input=move |event| set_root.set(event_target_value(&event))
                            />
                        </label>
                        {move || (!remote.get()).then(|| view! {
                            <label class="field">
                                <span>{move || copy.get().uv}</span>
                                <input
                                    type="text"
                                    prop:value=move || uv.get()
                                    placeholder=move || copy.get().uv_hint
                                    on:input=move |event| set_uv.set(event_target_value(&event))
                                />
                            </label>
                        })}
                        <label class="field">
                            <span>{move || copy.get().task}</span>
                            <div class="field-row">
                                <select class="studio-choice" on:change=move |event| set_task.set(event_target_value(&event))>
                                    {move || tasks.get().into_iter().map(|id| {
                                        let value = id.clone();
                                        let label = id.clone();
                                        view! { <option value=value selected=move || task.get() == id>{label}</option> }
                                    }).collect_view()}
                                </select>
                                <button type="button" class="ghost" on:click=move |_|read_tasks()>
                                    {move || copy.get().refresh_tasks}
                                </button>
                            </div>
                        </label>
                        {move || tasks.get().is_empty().then(|| view! {
                            <p class="note">{move || copy.get().task_waiting}</p>
                        })}
                        <div class="field-row">
                            <label class="field">
                                <span>{move || copy.get().iterations}</span>
                                <input
                                    type="number"
                                    prop:value=move || iterations.get()
                                    on:input=move |event| set_iterations.set(event_target_value(&event))
                                />
                            </label>
                            <label class="field">
                                <span>{move || copy.get().num_envs}</span>
                                <input
                                    type="number"
                                    prop:value=move || num_envs.get()
                                    on:input=move |event| set_num_envs.set(event_target_value(&event))
                                />
                            </label>
                        </div>
                        <div class="field-row">
                            <label class="field">
                                <span>{move || copy.get().seed}</span>
                                <input
                                    type="number"
                                    prop:value=move || seed.get()
                                    on:input=move |event| set_seed.set(event_target_value(&event))
                                />
                            </label>
                            <label class="field">
                                <span>{move || copy.get().save_interval}</span>
                                <input
                                    type="number"
                                    prop:value=move || save_interval.get()
                                    on:input=move |event| set_save_interval.set(event_target_value(&event))
                                />
                            </label>
                        </div>
                        <label class="field">
                            <span>{move || copy.get().resume_run}</span>
                            <input
                                type="text"
                                prop:value=move || resume_run.get()
                                placeholder=move || copy.get().resume_hint
                                on:input=move |event| set_resume_run.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().resume_checkpoint}</span>
                            <input
                                type="text"
                                prop:value=move || resume_checkpoint.get()
                                on:input=move |event| set_resume_checkpoint.set(event_target_value(&event))
                            />
                        </label>
                    </div>

                    <div class="form-actions">
                        <button class="ghost" type="button" on:click=move |_|close()>{move || locale.get().pick("取消","Cancel")}</button>
                        <button type="submit" class="primary" disabled=move || busy.get() || status.get().is_some_and(|s|s.running)>{move || copy.get().start}</button>
                    </div>

                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                </form></div></div></Show>
        </section>
    }
}

#[derive(Clone, Copy, PartialEq)]
enum TrainDialog {
    Teach,
    Choose,
    Managed,
    Cloud,
    Configure,
}
const FILTERS: [(&str, &str, &str); 10] = [
    ("", "全部状态", "All statuses"),
    ("starting", "正在启动", "Starting"),
    ("running", "运行中", "Running"),
    ("stopping", "正在停止", "Stopping"),
    ("completed", "已完成", "Completed"),
    ("failed", "训练失败", "Failed"),
    ("stopped", "已停止", "Stopped"),
    ("checking", "等待核验", "Awaiting verification"),
    ("interrupted", "历史状态不可恢复", "Unrecoverable history"),
    ("history", "历史记录", "History"),
];
fn matches_filter(phase: TrainingPhase, key: &str) -> bool {
    key.is_empty()
        || (key == "history" && phase != TrainingPhase::Running)
        || matches!(
            (phase, key),
            (TrainingPhase::Running, "running")
                | (TrainingPhase::Completed, "completed")
                | (TrainingPhase::Stopped, "stopped")
                | (TrainingPhase::Failed, "failed")
                | (TrainingPhase::Interrupted, "interrupted")
        )
}
