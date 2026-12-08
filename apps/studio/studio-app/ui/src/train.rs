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
    TrainingResume, TrainingStatus, TrainingTarget, TrainingView,
};
use crate::copy::{TrainText, catalog};
use crate::panel::Panel;
use crate::widgets::facts;

fn phase_label(phase: TrainingPhase, text: &TrainText) -> &'static str {
    match phase {
        TrainingPhase::Running => text.running,
        TrainingPhase::Stopped => text.stopped,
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

fn curve_view(points: Vec<CurvePoint>, waiting: &'static str) -> AnyView {
    if points.len() < 2 {
        return view! { <p class="note">{waiting}</p> }.into_any();
    }
    let polyline = curve_polyline(&points);
    view! {
        <svg class="curve" viewBox="0 0 100 100" role="img" aria-label="reward curve">
            <polyline
                points=polyline
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                vector-effect="non-scaling-stroke"
            ></polyline>
        </svg>
    }
    .into_any()
}

fn progress_facts(progress: &TrainingProgress, text: &TrainText) -> Vec<(&'static str, String)> {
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
pub fn TrainPanel(locale: ReadSignal<Locale>) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).train);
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
    let (num_envs, set_num_envs) = signal("4096".to_owned());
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

    let (library_path, set_library_path) = signal(None::<String>);
    if let Some(model) = crate::panel::take_model() {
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
            }
        });
    }
    let load_history = move || {
        spawn_local(async move {
            if let Ok(records) = api::training_history().await {
                set_history.set(records);
            }
        });
    };
    load_history();

    let poll = set_interval(
        move || {
            if busy.get() {
                return;
            }
            spawn_local(async move {
                if let Ok(next) = api::training_status().await
                    && next.view.is_some()
                {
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

    let read_tasks = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        let target = target_of(remote.get(), &uv.get(), &root.get(), &host.get());
        spawn_local(async move {
            match api::training_tasks(target).await {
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

    let open_details = move |id: String| {
        spawn_local(async move {
            match api::training_job(id).await {
                Ok(view) => set_details.set(Some(view)),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    view! {
        <section class="panel">
            {move || feedback.get().map(|message| view! { <p role="status">{message}</p> })}
            <div class="panel-head">
                <span class="kicker">{Panel::Train.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <div class="connect-grid">
                <form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    start(());
                }>
                    <div class="card-head">
                        <h2>{move || copy.get().target}</h2>
                        <div class="chips">
                            <button
                                type="button"
                                class="chip"
                                class:active=move || !remote.get()
                                on:click=move |_| set_remote.set(false)
                            >
                                {move || copy.get().local}
                            </button>
                            <button
                                type="button"
                                class="chip"
                                class:active=move || remote.get()
                                on:click=move |_| set_remote.set(true)
                            >
                                {move || copy.get().ssh}
                            </button>
                        </div>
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
                        {move || remote.get().then(|| view! {
                            <label class="field">
                                <span>{move || copy.get().host}</span>
                                <input
                                    type="text"
                                    prop:value=move || host.get()
                                    placeholder=move || copy.get().host_hint
                                    on:input=move |event| set_host.set(event_target_value(&event))
                                />
                            </label>
                        })}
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
                                <select on:change=move |event| set_task.set(event_target_value(&event))>
                                    {move || tasks.get().into_iter().map(|id| {
                                        let value = id.clone();
                                        let label = id.clone();
                                        view! { <option value=value selected=move || task.get() == id>{label}</option> }
                                    }).collect_view()}
                                </select>
                                <button type="button" class="ghost" on:click=read_tasks>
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
                        {move || if status.get().is_some_and(|status| status.running) {
                            view! {
                                <button
                                    type="button"
                                    class="secondary"
                                    disabled=move || busy.get()
                                    on:click=stop
                                >
                                    {move || if busy.get() { copy.get().stopping } else { copy.get().stop }}
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button type="submit" class="primary" disabled=move || busy.get()>
                                    {move || if busy.get() { copy.get().starting } else { copy.get().start }}
                                </button>
                            }.into_any()
                        }}
                    </div>

                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                </form>

                <aside class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().status}</h2>
                    </div>
                    {move || match status.get().and_then(|status| status.view) {
                        Some(view) => {
                            let text = copy.get();
                            let TrainingView {
                                record,
                                progress,
                                curve,
                                logs,
                            } = view;
                            let phase = phase_label(record.phase, &text);
                            let width = format!("{:.1}%", percent(&progress));
                            view! {
                                <div class="session-state">
                                    <span
                                        class="status-dot on"
                                        class:off=record.phase != TrainingPhase::Running
                                        aria-hidden="true"
                                    ></span>
                                    <div>
                                        <strong>{phase}</strong>
                                        <p class="endpoint">{format!("{} · {}", record.task, record.run_name)}</p>
                                    </div>
                                </div>
                                <div class="progress" aria-hidden="true">
                                    <span style=format!("width: {width}")></span>
                                </div>
                                {facts(progress_facts(&progress, &text))}
                                {curve_view(curve, text.curve_waiting)}
                                <div class="card-head">
                                    <h2>{text.checkpoints}</h2>
                                    <button type="button" class="ghost" on:click=refresh_checkpoints>
                                        {text.refresh}
                                    </button>
                                </div>
                                {checkpoints_view(checkpoints.get(), &record, &text, importing, feedback)}
                                <div class="card-head">
                                    <h2>{text.logs}</h2>
                                </div>
                                {log_view(logs, text.no_logs)}
                            }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().idle}</p>
                        }.into_any(),
                    }}
                </aside>
            </div>

            <div class="connect-grid">
                <div class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().history}</h2>
                        <button type="button" class="ghost" on:click=move |_| load_history()>
                            {move || copy.get().refresh}
                        </button>
                    </div>
                    {move || {
                        let records = history.get();
                        if records.is_empty() {
                            return view! { <p class="note">{move || copy.get().no_history}</p> }.into_any();
                        }
                        let text = copy.get();
                        view! {
                            <ul class="history">
                                {records.into_iter().map(|record| {
                                    let phase = phase_label(record.phase, &text);
                                    let id = record.id.clone();
                                    view! {
                                        <li class="history-row">
                                            <div>
                                                <strong>{record.task}</strong>
                                                <p class="endpoint">{format!("{} · {}", record.run_name, phase)}</p>
                                            </div>
                                            <button
                                                type="button"
                                                class="ghost"
                                                on:click=move |_| open_details(id.clone())
                                            >
                                                {text.open}
                                            </button>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any()
                    }}
                </div>

                <div class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().details}</h2>
                    </div>
                    {move || match details.get() {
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
                                <div class="session-state">
                                    <span class="status-dot on" class:off=true aria-hidden="true"></span>
                                    <div>
                                        <strong>{phase_label(record.phase, &text)}</strong>
                                        <p class="endpoint">{format!("{} · {}", record.task, record.run_name)}</p>
                                    </div>
                                </div>
                                <div class="progress" aria-hidden="true">
                                    <span style=format!("width: {width}")></span>
                                </div>
                                {facts(progress_facts(&progress, &text))}
                                {curve_view(curve, text.curve_waiting)}
                                <div class="card-head">
                                    <h2>{text.checkpoints}</h2>
                                </div>
                                {checkpoints_view(checkpoints, &record, &text, importing, feedback)}
                                <div class="card-head">
                                    <h2>{text.logs}</h2>
                                </div>
                                {log_view(logs, text.no_logs)}
                            }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().no_history}</p>
                        }.into_any(),
                    }}
                </div>
            </div>
        </section>
    }
}
