//! The Simulate panel: start the MuJoCo body and the real `robotd`, gate a
//! model against the observation/action contract, and record live state.
//!
//! This panel orchestrates the repository's twin; it does not simulate physics.
//! Every action goes through a typed Tauri command, and the session it creates
//! is the same one the Connect panel uses.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    self, EnvironmentFact, EnvironmentItem, EnvironmentRequest, ModelShape, RecordingSummary,
    SessionFacts, SimPhase, SimRequest, SimStatus,
};
use crate::copy::{SimulateText, catalog};
use crate::panel::Panel;
use crate::viewer::SimViewer;

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn env_label(item: EnvironmentItem, text: &SimulateText) -> &'static str {
    match item {
        EnvironmentItem::Repository => text.env_repository,
        EnvironmentItem::Virtualenv => text.env_virtualenv,
        EnvironmentItem::DuckBody => text.env_duck_body,
        EnvironmentItem::Robotd => text.env_robotd,
        EnvironmentItem::Params => text.env_params,
        EnvironmentItem::OnnxRuntime => text.env_ort,
    }
}

fn phase_label(phase: SimPhase, text: &SimulateText) -> &'static str {
    match phase {
        SimPhase::Stopped => text.down,
        SimPhase::Running => text.up,
        SimPhase::Failed => text.failed,
    }
}

#[component]
pub fn SimulatePanel(
    session: ReadSignal<Option<SessionFacts>>,
    set_session: WriteSignal<Option<SessionFacts>>,
    locale: ReadSignal<Locale>,
) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).simulate);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Simulate.index()]);

    let (rl_root, set_rl_root) = signal(String::new());
    let (robotd, set_robotd) = signal(String::new());
    let (params, set_params) = signal(String::new());
    let (scene, set_scene) = signal(String::new());
    let (ort, set_ort) = signal(String::new());
    let (sim, set_sim) = signal(Option::<SimStatus>::None);
    let (environment, set_environment) = signal(Vec::<EnvironmentFact>::new());
    let (checking, set_checking) = signal(false);
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let (model_path, set_model_path) = signal(String::new());
    let (model, set_model) = signal(Option::<ModelShape>::None);
    let (inspecting, set_inspecting) = signal(false);

    let (record_path, set_record_path) = signal(String::new());
    let (recording, set_recording) = signal(Option::<RecordingSummary>::None);
    let (recording_on, set_recording_on) = signal(false);

    let start = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        set_busy.set(true);
        let request = SimRequest {
            rl_root: rl_root.get(),
            robotd: robotd.get(),
            params: params.get(),
            scene: blank(scene.get()),
            ort: blank(ort.get()),
        };
        spawn_local(async move {
            match api::sim_start(request).await {
                Ok(started) => {
                    set_session.set(started.session);
                    match api::sim_status().await {
                        Ok(status) => set_sim.set(Some(status)),
                        Err(failure) => set_error.set(Some(failure.coded())),
                    }
                }
                Err(failure) => set_error.set(Some(failure.coded())),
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
            if let Ok(Some(summary)) = api::stop_recording().await {
                set_recording.set(Some(summary));
            }
            set_recording_on.set(false);
            match api::sim_stop().await {
                Ok(stopped) => {
                    set_session.set(stopped.session);
                    set_sim.set(None);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_busy.set(false);
        });
    };

    let refresh = move |_| {
        spawn_local(async move {
            match api::sim_status().await {
                Ok(status) => set_sim.set(Some(status)),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let check_environment = move |_| {
        if checking.get() {
            return;
        }
        set_error.set(None);
        set_checking.set(true);
        let request = EnvironmentRequest {
            rl_root: rl_root.get(),
            robotd: robotd.get(),
            params: params.get(),
            ort: blank(ort.get()),
        };
        spawn_local(async move {
            match api::environment_check(request).await {
                Ok(facts) => set_environment.set(facts),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_checking.set(false);
        });
    };

    let inspect = move |_| {
        if inspecting.get() {
            return;
        }
        set_error.set(None);
        set_inspecting.set(true);
        let path = model_path.get();
        spawn_local(async move {
            match api::inspect_model(path).await {
                Ok(shape) => set_model.set(Some(shape)),
                Err(failure) => {
                    set_model.set(None);
                    set_error.set(Some(failure.coded()));
                }
            }
            set_inspecting.set(false);
        });
    };

    let begin_recording = move |_| {
        set_error.set(None);
        let path = record_path.get();
        spawn_local(async move {
            match api::start_recording(path).await {
                Ok(_) => {
                    set_recording.set(None);
                    set_recording_on.set(true);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let finish_recording = move |_| {
        spawn_local(async move {
            match api::stop_recording().await {
                Ok(summary) => set_recording.set(summary),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_recording_on.set(false);
        });
    };

    view! {
        <section class="panel">
            <div class="panel-head">
                <span class="kicker">{Panel::Simulate.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <SimViewer locale=locale rl_root=rl_root set_rl_root=set_rl_root />

            <div class="connect-grid">
                <form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    start(());
                }>
                    <div class="card-head">
                        <h2>{move || copy.get().twin}</h2>
                        <p class="note">{move || copy.get().twin_hint}</p>
                    </div>
                    <div class="fields">
                        <label class="field">
                            <span>{move || copy.get().rl_root}</span>
                            <input
                                type="text"
                                prop:value=move || rl_root.get()
                                placeholder=move || copy.get().rl_root_hint
                                on:input=move |event| set_rl_root.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().robotd}</span>
                            <input
                                type="text"
                                prop:value=move || robotd.get()
                                placeholder=move || copy.get().robotd_hint
                                on:input=move |event| set_robotd.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().params}</span>
                            <input
                                type="text"
                                prop:value=move || params.get()
                                placeholder=move || copy.get().params_hint
                                on:input=move |event| set_params.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().scene}</span>
                            <input
                                type="text"
                                prop:value=move || scene.get()
                                placeholder=move || copy.get().scene_hint
                                on:input=move |event| set_scene.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().ort}</span>
                            <input
                                type="text"
                                prop:value=move || ort.get()
                                placeholder=move || copy.get().ort_hint
                                on:input=move |event| set_ort.set(event_target_value(&event))
                            />
                        </label>
                    </div>

                    <div class="form-actions">
                        {move || if sim.get().is_some() {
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

                    <div class="card-head">
                        <h2>{move || copy.get().environment}</h2>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || checking.get()
                            on:click=check_environment
                        >
                            {move || copy.get().check_environment}
                        </button>
                    </div>
                    {move || {
                        let facts = environment.get();
                        if facts.is_empty() {
                            return ().into_any();
                        }
                        let text = copy.get();
                        view! {
                            <ul class="history">
                                {facts.into_iter().map(|fact| {
                                    let state = if fact.ok { text.ready } else { text.missing };
                                    view! {
                                        <li class="history-row">
                                            <div>
                                                <strong>{env_label(fact.item, &text)}</strong>
                                                <p class="endpoint">{fact.path}</p>
                                            </div>
                                            <span class="chip static" class:online=fact.ok>{state}</span>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_any()
                    }}

                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                </form>

                <aside class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().status}</h2>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || sim.get().is_none()
                            on:click=refresh
                        >
                            {move || copy.get().refresh}
                        </button>
                    </div>
                    {move || match sim.get() {
                        Some(status) => {
                            let text = copy.get();
                            let body = phase_label(status.body, &text);
                            let robot = phase_label(status.robot, &text);
                            let portal = status.facts.as_ref().map(|facts| facts.body_port.to_string());
                            let socket = status.facts.as_ref().map(|facts| facts.socket.clone());
                            view! {
                                <div class="session-state">
                                    <span class="status-dot on" class:off=!status.body_health aria-hidden="true"></span>
                                    <div>
                                        <strong>{if status.running { text.up } else { text.down }}</strong>
                                        <p class="endpoint">{format!("{}: {body} · {}: {robot}", text.body, text.robot)}</p>
                                    </div>
                                </div>
                                <dl class="session-facts">
                                    <div>
                                        <dt>{text.body_port}</dt>
                                        <dd>{portal.unwrap_or_else(|| "—".to_owned())}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.socket}</dt>
                                        <dd>{socket.unwrap_or_else(|| "—".to_owned())}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.body}</dt>
                                        <dd>{body}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.robot}</dt>
                                        <dd>{robot}</dd>
                                    </div>
                                </dl>
                            }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().no_simulation}</p>
                        }.into_any(),
                    }}
                </aside>
            </div>

            <div class="connect-grid">
                <div class="card connect-form">
                    <div class="card-head">
                        <h2>{move || copy.get().model}</h2>
                    </div>
                    <div class="fields">
                        <label class="field">
                            <span>{move || copy.get().model_path}</span>
                            <input
                                type="text"
                                prop:value=move || model_path.get()
                                on:input=move |event| set_model_path.set(event_target_value(&event))
                            />
                        </label>
                    </div>
                    <div class="form-actions">
                        <button
                            type="button"
                            class="primary"
                            disabled=move || inspecting.get()
                            on:click=inspect
                        >
                            {move || copy.get().inspect}
                        </button>
                    </div>
                    {move || match model.get() {
                        Some(shape) => {
                            let text = copy.get();
                            let graph = if shape.recurrent { text.recurrent } else { text.feedforward };
                            let state = shape.layers.zip(shape.hidden).map(|(layers, hidden)| {
                                format!("{layers} × {hidden}")
                            });
                            view! {
                                <dl class="session-facts">
                                    <div>
                                        <dt>{text.contract}</dt>
                                        <dd>{shape.contract}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.graph}</dt>
                                        <dd>{graph}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.observation}</dt>
                                        <dd>{shape.observation}</dd>
                                    </div>
                                    <div>
                                        <dt>{text.action}</dt>
                                        <dd>{shape.action}</dd>
                                    </div>
                                    {state.map(|state| view! {
                                        <div>
                                            <dt>{text.state}</dt>
                                            <dd>{state}</dd>
                                        </div>
                                    })}
                                </dl>
                            }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().gate_waiting}</p>
                        }.into_any(),
                    }}
                </div>

                <div class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().recording}</h2>
                    </div>
                    <div class="fields">
                        <label class="field">
                            <span>{move || copy.get().record_path}</span>
                            <input
                                type="text"
                                prop:value=move || record_path.get()
                                placeholder=move || copy.get().record_path_hint
                                on:input=move |event| set_record_path.set(event_target_value(&event))
                            />
                        </label>
                    </div>
                    <div class="form-actions">
                        {move || if recording_on.get() {
                            view! {
                                <button type="button" class="secondary" on:click=finish_recording>
                                    {move || copy.get().record_stop}
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button
                                    type="button"
                                    class="primary"
                                    disabled=move || session.get().is_none()
                                    on:click=begin_recording
                                >
                                    {move || copy.get().record_start}
                                </button>
                            }.into_any()
                        }}
                        {move || recording.get().map(|summary| {
                            let text = copy.get();
                            view! {
                                <span class="recording-count">
                                    {format!("{}: {} {}", text.recorded, summary.rows, text.rows)}
                                </span>
                            }
                        })}
                    </div>
                </div>
            </div>

            <div class="card logs-card">
                <div class="card-head">
                    <h2>{move || copy.get().logs}</h2>
                </div>
                {move || match sim.get() {
                    Some(status) => {
                        let text = copy.get();
                        view! {
                            <div class="log-columns">
                                <div>
                                    <h3>{text.body}</h3>
                                    <pre class="logs">{status.logs.body.join("\n")}</pre>
                                </div>
                                <div>
                                    <h3>{text.robot}</h3>
                                    <pre class="logs">{status.logs.robot.join("\n")}</pre>
                                </div>
                            </div>
                        }.into_any()
                    }
                    None => view! { <p class="note">{move || copy.get().no_logs}</p> }.into_any(),
                }}
            </div>
        </section>
    }
}
