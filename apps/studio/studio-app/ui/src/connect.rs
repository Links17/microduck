//! The Connect panel: the one shell panel with a real action.
//!
//! Its state is the session table in `src-tauri`; its live numbers are the
//! `robot-state` events. Everything else on this page is derived from a typed
//! `robot.policies` / `robot.skills` read.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    ConnectRequest, IntentRequest, PolicySummary, RobotStateView, SessionFacts, SkillSummary,
    TransportKind,
};
use crate::copy::catalog;
use crate::panel::Panel;

fn refresh_robot(
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
    error: WriteSignal<Option<String>>,
) {
    spawn_local(async move {
        match crate::api::policies().await {
            Ok(summary) => policies.set(Some(summary)),
            Err(failure) => {
                error.set(Some(failure.coded()));
                return;
            }
        }
        match crate::api::skills().await {
            Ok(list) => skills.set(Some(list)),
            Err(failure) => error.set(Some(failure.coded())),
        }
    });
}

fn connect_robot(
    request: ConnectRequest,
    session: WriteSignal<Option<SessionFacts>>,
    busy: WriteSignal<bool>,
    error: WriteSignal<Option<String>>,
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
) {
    spawn_local(async move {
        match crate::api::connect(request).await {
            Ok(facts) => {
                session.set(Some(facts));
                refresh_robot(policies, skills, error);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
        busy.set(false);
    });
}

fn disconnect_robot(
    session: WriteSignal<Option<SessionFacts>>,
    robot_state: WriteSignal<Option<RobotStateView>>,
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
    busy: WriteSignal<bool>,
    error: WriteSignal<Option<String>>,
) {
    spawn_local(async move {
        match crate::api::disconnect().await {
            Ok(_) => {
                session.set(None);
                robot_state.set(None);
                policies.set(None);
                skills.set(None);
                error.set(None);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
        busy.set(false);
    });
}

fn send_intent(
    request: IntentRequest,
    error: WriteSignal<Option<String>>,
    note: WriteSignal<Option<String>>,
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
    locale: ReadSignal<Locale>,
) {
    spawn_local(async move {
        match crate::api::intent(request).await {
            Ok(outcome) => {
                let message = match outcome.reason {
                    Some(reason) => reason,
                    None => catalog(locale.get()).connect.accepted.to_owned(),
                };
                note.set(Some(message));
                refresh_robot(policies, skills, error);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
    });
}

#[component]
pub fn ConnectPanel(
    session: ReadSignal<Option<SessionFacts>>,
    set_session: WriteSignal<Option<SessionFacts>>,
    robot_state: ReadSignal<Option<RobotStateView>>,
    set_robot_state: WriteSignal<Option<RobotStateView>>,
    locale: ReadSignal<Locale>,
) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).connect);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Connect.index()]);

    let (kind, set_kind) = signal(TransportKind::Lan);
    let (host, set_host) = signal("microduck.local".to_owned());
    let (port, set_port) = signal("8443".to_owned());
    let (socket, set_socket) = signal("/tmp/robotd.sock".to_owned());
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let (policies, set_policies) = signal(Option::<PolicySummary>::None);
    let (skills, set_skills) = signal(Option::<Vec<SkillSummary>>::None);
    let (note, set_note) = signal(Option::<String>::None);

    let submit = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        if busy.get() || session.get().is_some() {
            return;
        }
        let request = match kind.get() {
            TransportKind::Lan => {
                let host = host.get().trim().to_owned();
                let port = match port.get().trim() {
                    "" => None,
                    value => match value.parse::<u16>() {
                        Ok(port) if port > 0 => Some(port),
                        _ => {
                            set_error
                                .set(Some(catalog(locale.get()).connect.invalid_port.to_owned()));
                            return;
                        }
                    },
                };
                ConnectRequest::Lan { host, port }
            }
            TransportKind::Unix => ConnectRequest::Unix {
                socket: socket.get().trim().to_owned(),
            },
        };
        set_error.set(None);
        set_note.set(None);
        set_busy.set(true);
        connect_robot(
            request,
            set_session,
            set_busy,
            set_error,
            set_policies,
            set_skills,
        );
    };

    let disconnect = move |_| {
        if busy.get() {
            return;
        }
        set_busy.set(true);
        set_note.set(None);
        disconnect_robot(
            set_session,
            set_robot_state,
            set_policies,
            set_skills,
            set_busy,
            set_error,
        );
    };

    let refresh = move |_| {
        set_error.set(None);
        set_note.set(None);
        refresh_robot(set_policies, set_skills, set_error);
    };

    view! {
        <section class="panel">
            <div class="panel-head">
                <span class="kicker">{Panel::Connect.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <div class="connect-grid">
                <form class="card connect-form" on:submit=submit>
                    <div class="segmented" role="group" aria-label="Transport">
                        <button
                            type="button"
                            class="segment"
                            class:active=move || kind.get() == TransportKind::Lan
                            on:click=move |_| set_kind.set(TransportKind::Lan)
                        >
                            {move || copy.get().lan}
                        </button>
                        <button
                            type="button"
                            class="segment"
                            class:active=move || kind.get() == TransportKind::Unix
                            on:click=move |_| set_kind.set(TransportKind::Unix)
                        >
                            {move || copy.get().unix}
                        </button>
                    </div>

                    {move || match kind.get() {
                        TransportKind::Lan => view! {
                            <div class="fields">
                                <label class="field">
                                    <span>{move || copy.get().address}</span>
                                    <input
                                        type="text"
                                        prop:value=move || host.get()
                                        placeholder=move || copy.get().address_hint
                                        on:input=move |event| set_host.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field field-port">
                                    <span>{move || copy.get().port}</span>
                                    <input
                                        type="number"
                                        min="1"
                                        max="65535"
                                        prop:value=move || port.get()
                                        on:input=move |event| set_port.set(event_target_value(&event))
                                    />
                                </label>
                            </div>
                        }.into_any(),
                        TransportKind::Unix => view! {
                            <div class="fields">
                                <label class="field">
                                    <span>{move || copy.get().socket}</span>
                                    <input
                                        type="text"
                                        prop:value=move || socket.get()
                                        placeholder=move || copy.get().socket_hint
                                        on:input=move |event| set_socket.set(event_target_value(&event))
                                    />
                                </label>
                            </div>
                        }.into_any(),
                    }}

                    <div class="form-actions">
                        {move || if session.get().is_some() {
                            view! {
                                <button type="button" class="secondary" on:click=disconnect>
                                    {move || copy.get().disconnect}
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button type="submit" class="primary" disabled=move || busy.get()>
                                    {move || if busy.get() { copy.get().connecting } else { copy.get().connect }}
                                </button>
                            }.into_any()
                        }}
                    </div>

                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                    {move || note.get().map(|message| view! {
                        <p class="intent-note">{message}</p>
                    })}
                </form>

                <aside class="card session-card">
                    <h2>{move || copy.get().session}</h2>
                    {move || match session.get() {
                        Some(facts) => {
                            let SessionFacts { kind, endpoint, peer_id, api_version, rotate, .. } = facts;
                            let channel = match kind {
                                TransportKind::Lan => copy.get_untracked().lan,
                                TransportKind::Unix => copy.get_untracked().unix,
                            };
                            let peer = peer_id.unwrap_or_else(|| copy.get_untracked().unknown.to_owned());
                            let api = api_version
                                .map(|value| value.to_string())
                                .unwrap_or_else(|| copy.get_untracked().unknown.to_owned());
                            let rotate = rotate
                                .map(|value| format!("{value}°"))
                                .unwrap_or_else(|| copy.get_untracked().unknown.to_owned());
                            view! {
                                <div class="session-state">
                                    <span class="status-dot on" aria-hidden="true"></span>
                                    <div>
                                        <strong>{move || copy.get().connected}</strong>
                                        <p class="endpoint">{endpoint}</p>
                                    </div>
                                </div>
                                <dl class="session-facts">
                                    <div>
                                        <dt>{move || copy.get().channel}</dt>
                                        <dd>{channel}</dd>
                                    </div>
                                    <div>
                                        <dt>{move || copy.get().peer}</dt>
                                        <dd>{peer}</dd>
                                    </div>
                                    <div>
                                        <dt>{move || copy.get().api}</dt>
                                        <dd>{api}</dd>
                                    </div>
                                    <div>
                                        <dt>{move || copy.get().rotate}</dt>
                                        <dd>{rotate}</dd>
                                    </div>
                                </dl>
                            }.into_any()
                        }
                        None => view! {
                            <div class="session-state">
                                <span class="status-dot" aria-hidden="true"></span>
                                <div>
                                    <strong>{move || copy.get().not_connected}</strong>
                                    <p class="endpoint">{move || copy.get().live_waiting}</p>
                                </div>
                            </div>
                        }.into_any(),
                    }}
                </aside>
            </div>

            <div class="card live-card">
                <div class="card-head">
                    <h2>{move || copy.get().live}</h2>
                    <button
                        type="button"
                        class="ghost"
                        disabled=move || session.get().is_none()
                        on:click=refresh
                    >
                        {move || copy.get().refresh}
                    </button>
                </div>
                {move || match robot_state.get() {
                    Some(state) => {
                        let text = copy.get();
                        let policy = if state.policy.is_empty() {
                            text.unknown.to_owned()
                        } else {
                            state.policy
                        };
                        let posture = if state.safety.fallen {
                            text.fallen
                        } else {
                            text.upright
                        };
                        let facts = [
                            (text.policy.to_owned(), policy),
                            (text.control_loop.to_owned(), format!("{:.1} Hz", state.control_loop.hz)),
                            (text.posture.to_owned(), posture.to_owned()),
                            (
                                text.position.to_owned(),
                                format!("{:.2}, {:.2} m", state.odom.position[0], state.odom.position[1]),
                            ),
                            (text.joints.to_owned(), state.joints.len().to_string()),
                        ];
                        view! {
                            <div class="live-grid">
                                {facts.into_iter().map(|(label, value)| view! {
                                    <div class="fact">
                                        <span class="fact-label">{label}</span>
                                        <span class="fact-value">{value}</span>
                                    </div>
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                    None => view! { <p class="note">{move || copy.get().live_waiting}</p> }.into_any(),
                }}
            </div>

            <div class="card robot-card">
                <div class="card-head">
                    <h2>{move || copy.get().policies}</h2>
                </div>
                {move || match policies.get() {
                    Some(summary) => {
                        let text = copy.get();
                        let mode = summary.mode;
                        let enabled = if summary.enabled { text.enabled } else { text.disabled };
                        let change_error = summary.change_error;
                        view! {
                            <div class="policy-meta">
                                <span>{format!("{}: {}", text.mode, mode)}</span>
                                <span class="policy-state">{enabled}</span>
                            </div>
                            <div class="policy-list">
                                {summary.slots.into_iter().map(|slot| {
                                    let path = slot.path.unwrap_or_else(|| "—".to_owned());
                                    let origin = slot.origin.unwrap_or_default();
                                    let slot_error = slot.error;
                                    view! {
                                        <div class="policy-row">
                                            <span class="policy-slot">{slot.slot}</span>
                                            <span class="policy-path">{path}</span>
                                            <span class="policy-origin">{origin}</span>
                                            {slot_error.map(|message| view! {
                                                <span class="policy-error">{message}</span>
                                            })}
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                            {change_error.map(|message| view! {
                                <p class="error-banner">{message}</p>
                            })}
                        }.into_any()
                    }
                    None => view! { <p class="note">{move || copy.get().empty_policies}</p> }.into_any(),
                }}

                <div class="card-head robot-head">
                    <h2>{move || copy.get().skills}</h2>
                    <div class="intent-row">
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || session.get().is_none()
                            on:click=move |_| send_intent(
                                IntentRequest::Stop, set_error, set_note, set_policies, set_skills, locale,
                            )
                        >
                            {move || copy.get().stop}
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || session.get().is_none()
                            on:click=move |_| send_intent(
                                IntentRequest::Relax, set_error, set_note, set_policies, set_skills, locale,
                            )
                        >
                            {move || copy.get().relax}
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || session.get().is_none()
                            on:click=move |_| send_intent(
                                IntentRequest::Init, set_error, set_note, set_policies, set_skills, locale,
                            )
                        >
                            {move || copy.get().init}
                        </button>
                    </div>
                </div>

                {move || match skills.get() {
                    Some(list) => {
                        let text = copy.get();
                        view! {
                            <div class="skill-grid">
                                {list.into_iter().map(|skill| {
                                    let name = skill.name.clone();
                                    let label = if skill.built_in {
                                        format!("{} · {}", skill.name, text.built_in)
                                    } else {
                                        skill.name
                                    };
                                    view! {
                                        <button
                                            type="button"
                                            class="skill"
                                            on:click=move |_| send_intent(
                                                IntentRequest::Run { skill: name.clone() },
                                                set_error, set_note, set_policies, set_skills, locale,
                                            )
                                        >
                                            {label}
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                    None => view! { <p class="note">{move || copy.get().empty_skills}</p> }.into_any(),
                }}
            </div>
        </section>
    }
}
