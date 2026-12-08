//! The Deploy panel: fetch a published policy, or load a slot from a path, and
//! report what the duck actually runs afterwards.
//!
//! The two mechanisms are different on purpose: a networked duck reaches a
//! policy through `policy.fetch` and its own library, while a duck sharing this
//! filesystem (the simulation twin, or a developer board) can be handed an
//! absolute path. Loading by path is shown with its hash and needs an explicit
//! confirmation; an accepted load whose slot fell back is reported as
//! uncertain, never as success.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    self, FetchRequest, FetchSummary, LoadOutcome, LoadPolicyRequest, ModelRecord, PolicySummary,
    SessionFacts,
};
use crate::copy::catalog;
use crate::panel::Panel;
use crate::widgets::facts;

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

fn option(value: &Option<String>) -> String {
    value.clone().unwrap_or_else(|| "—".to_owned())
}

#[component]
pub fn DeployPanel(
    session: ReadSignal<Option<SessionFacts>>,
    locale: ReadSignal<Locale>,
) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).deploy);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Deploy.index()]);

    let (policies, set_policies) = signal(Option::<PolicySummary>::None);
    let (models, set_models) = signal(Vec::<ModelRecord>::new());
    let (slot, set_slot) = signal(String::new());
    let (path, set_path) = signal(String::new());
    let (confirmed, set_confirmed) = signal(false);
    let (outcome, set_outcome) = signal(Option::<LoadOutcome>::None);

    let (repo, set_repo) = signal(String::new());
    let (revision, set_revision) = signal(String::new());
    let (file, set_file) = signal(String::new());
    let (fetched, set_fetched) = signal(Option::<FetchSummary>::None);

    let (loading, set_loading) = signal(false);
    let (fetching, set_fetching) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let refresh = move || {
        spawn_local(async move {
            if let Ok(list) = api::models_list(None).await {
                set_models.set(list);
            }
        });
        if session.get_untracked().is_none() {
            set_policies.set(None);
            set_outcome.set(None);
            set_slot.set(String::new());
            return;
        }
        spawn_local(async move {
            match api::policies().await {
                Ok(summary) => {
                    if let Some(first) = summary.slots.first()
                        && (slot.get_untracked().is_empty()
                            || !summary
                                .slots
                                .iter()
                                .any(|entry| entry.slot == slot.get_untracked()))
                    {
                        set_slot.set(first.slot.clone());
                    }
                    set_policies.set(Some(summary));
                }
                Err(failure) => {
                    set_policies.set(None);
                    if session.get_untracked().is_some() {
                        set_error.set(Some(failure.coded()));
                    }
                }
            }
        });
    };

    Effect::new(move |_| {
        session.track();
        refresh();
    });

    let fetch = move |_| {
        if fetching.get() {
            return;
        }
        set_error.set(None);
        let request = FetchRequest {
            repo: repo.get(),
            revision: blank(revision.get()),
            file: blank(file.get()),
        };
        set_fetching.set(true);
        spawn_local(async move {
            match api::fetch_policy(request).await {
                Ok(summary) => {
                    set_path.set(summary.path.clone());
                    set_fetched.set(Some(summary));
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_fetching.set(false);
        });
    };

    let load = move |_| {
        if loading.get() {
            return;
        }
        set_error.set(None);
        let request = LoadPolicyRequest {
            slot: slot.get(),
            path: blank(path.get()),
        };
        set_loading.set(true);
        spawn_local(async move {
            match api::robot_load_policy(request).await {
                Ok(result) => {
                    set_outcome.set(Some(result));
                    if let Ok(summary) = api::policies().await {
                        set_policies.set(Some(summary));
                    }
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_loading.set(false);
        });
    };

    let use_model = move |id: String| {
        spawn_local(async move {
            match api::model_path(id).await {
                Ok(local) => {
                    set_path.set(local);
                    set_confirmed.set(false);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    if let Some(model) = crate::panel::take_model() {
        use_model(model.id);
    }

    view! {
        <section class="panel">
            <div class="panel-head">
                <span class="kicker">{Panel::Deploy.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <div class="connect-grid">
                <form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    fetch(());
                }>
                    <div class="card-head">
                        <h2>{move || copy.get().fetch_title}</h2>
                    </div>
                    <div class="fields train-fields">
                        <label class="field">
                            <span>{move || copy.get().repo}</span>
                            <input
                                type="text"
                                prop:value=move || repo.get()
                                placeholder=move || copy.get().repo_hint
                                on:input=move |event| set_repo.set(event_target_value(&event))
                            />
                        </label>
                        <div class="field-row">
                            <label class="field">
                                <span>{move || copy.get().revision}</span>
                                <input
                                    type="text"
                                    prop:value=move || revision.get()
                                    placeholder=move || copy.get().revision_hint
                                    on:input=move |event| set_revision.set(event_target_value(&event))
                                />
                            </label>
                            <label class="field">
                                <span>{move || copy.get().file}</span>
                                <input
                                    type="text"
                                    prop:value=move || file.get()
                                    placeholder=move || copy.get().file_hint
                                    on:input=move |event| set_file.set(event_target_value(&event))
                                />
                            </label>
                        </div>
                    </div>
                    <div class="form-actions">
                        <button
                            type="submit"
                            class="primary"
                            disabled=move || fetching.get() || session.get().is_none()
                        >
                            {move || if fetching.get() { copy.get().fetching } else { copy.get().fetch }}
                        </button>
                        <button type="button" class="ghost" on:click=move |_| refresh()>
                            {move || copy.get().refresh}
                        </button>
                    </div>
                    {move || match fetched.get() {
                        Some(summary) => {
                            let text = copy.get();
                            let fields = vec![
                                (text.fetched, summary.path.clone()),
                                (text.repo, summary.repo.clone()),
                                (text.revision, summary.revision.clone()),
                                (text.origin, summary.origin.clone()),
                                (text.commit, option(&summary.commit)),
                                (text.file, summary.file.clone()),
                            ];
                            view! { {facts(fields)} }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().note_local}</p>
                        }.into_any(),
                    }}
                </form>

                <div class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().target}</h2>
                    </div>
                    {move || if session.get().is_none() {
                        view! { <p class="note">{move || copy.get().not_connected}</p> }.into_any()
                    } else {
                        view! {
                            <form on:submit=move |event: leptos::ev::SubmitEvent| {
                                event.prevent_default();
                                load(());
                            }>
                                <div class="fields train-fields">
                                    <label class="field">
                                        <span>{move || copy.get().slot}</span>
                                        <select
                                            prop:value=move || slot.get()
                                            on:change=move |event| set_slot.set(event_target_value(&event))
                                        >
                                            {move || policies.get().map(|summary| {
                                                summary.slots.into_iter().map(|entry| {
                                                    let value = entry.slot.clone();
                                                    let label = entry.slot.clone();
                                                    view! { <option value=value>{label}</option> }
                                                }).collect_view()
                                            })}
                                        </select>
                                    </label>
                                    <label class="field">
                                        <span>{move || copy.get().path}</span>
                                        <input
                                            type="text"
                                            prop:value=move || path.get()
                                            placeholder=move || copy.get().path_hint
                                            on:input=move |event| set_path.set(event_target_value(&event))
                                        />
                                    </label>
                                </div>
                                <label class="check">
                                    <input
                                        type="checkbox"
                                        prop:checked=move || confirmed.get()
                                        on:change=move |event| set_confirmed.set(event_target_checked(&event))
                                    />
                                    <span>{move || copy.get().confirm_hint}</span>
                                </label>
                                <div class="form-actions">
                                    <button
                                        type="submit"
                                        class="primary"
                                        disabled=move || {
                                            loading.get()
                                                || !confirmed.get()
                                                || slot.get_untracked().is_empty()
                                                || path.get().trim().is_empty()
                                        }
                                    >
                                        {move || if loading.get() { copy.get().loading } else { copy.get().load }}
                                    </button>
                                </div>
                            </form>
                            {move || policies.get().map(|summary| {
                                let text = copy.get();
                                if summary.slots.is_empty() {
                                    return view! { <p class="note">{text.empty_slots}</p> }.into_any();
                                }
                                view! {
                                    <ul class="history">
                                        {summary.slots.into_iter().map(|entry| {
                                            view! {
                                                <li class="history-row">
                                                    <div>
                                                        <strong>{entry.slot}</strong>
                                                        <p class="endpoint">
                                                            {format!("{} · {}", text.origin, option(&entry.path))}
                                                        </p>
                                                    </div>
                                                </li>
                                            }
                                        }).collect_view()}
                                    </ul>
                                }.into_any()
                            })}
                            {move || outcome.get().map(|outcome| {
                                let text = copy.get();
                                let state = if outcome.accepted { text.accepted } else { text.refused };
                                let actual = outcome.slot.as_ref().and_then(|entry| entry.path.clone());
                                view! {
                                    <div class:warning-banner=outcome.uncertain class="note">
                                        <strong>{state}</strong>
                                        {outcome.reason.map(|reason| view! { <p>{reason}</p> })}
                                        {outcome.uncertain.then(|| view! {
                                            <p>{text.uncertain}</p>
                                        })}
                                        {actual.map(|actual| view! {
                                            <p>{format!("{}: {actual}", text.actual)}</p>
                                        })}
                                    </div>
                                }.into_any()
                            })}
                        }.into_any()
                    }}
                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                </div>
            </div>

            <div class="card session-card">
                <div class="card-head">
                    <h2>{move || copy.get().library}</h2>
                </div>
                {move || {
                    let records = models.get();
                    if records.is_empty() {
                        return view! { <p class="note">{move || copy.get().library_empty}</p> }.into_any();
                    }
                    let text = copy.get();
                    view! {
                        <ul class="history">
                            {records.into_iter().map(|record| {
                                let id = record.id.clone();
                                view! {
                                    <li class="history-row">
                                        <div>
                                            <strong>{record.name}</strong>
                                            <p class="endpoint">{format!("{} {}", text.sha256, short_hash(&record.sha256))}</p>
                                        </div>
                                        <button
                                            type="button"
                                            class="ghost"
                                            disabled=move || session.get().is_none()
                                            on:click=move |_| use_model(id.clone())
                                        >
                                            {text.use_model}
                                        </button>
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    }.into_any()
                }}
                <p class="note">{move || copy.get().note_local}</p>
            </div>
        </section>
    }
}

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}
