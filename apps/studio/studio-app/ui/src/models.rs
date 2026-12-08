//! The Models panel: the local library, import, rename, delete, export and
//! publish.
//!
//! Every action goes through a typed command; the library and the ONNX gate
//! belong to `studio-runtime`, and this panel only assembles requests and shows
//! what came back. The SHA256 shown is the hash of the stored file.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    self, ExportRequest, ModelKind, ModelOrigin, ModelRecord, PublishKind, PublishRequest,
    TrainingTarget,
};
use crate::copy::{ModelsText, catalog};
use crate::panel::Panel;
use crate::widgets::facts;

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}

fn kind_label(kind: ModelKind, text: &ModelsText) -> &'static str {
    match kind {
        ModelKind::Checkpoint => text.kind_checkpoint,
        ModelKind::Onnx => text.kind_onnx,
    }
}

fn origin_label(origin: ModelOrigin, text: &ModelsText) -> &'static str {
    match origin {
        ModelOrigin::Imported => text.import,
        ModelOrigin::Exported => text.export,
        ModelOrigin::Fetched => text.fetched,
    }
}

fn contract_label(record: &ModelRecord) -> String {
    match &record.contract {
        Some(contract) => format!(
            "{} · {} → {}",
            contract.name, contract.observation, contract.action
        ),
        None => "—".to_owned(),
    }
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

fn matches_query(record: &ModelRecord, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || record.name.to_lowercase().contains(&needle)
        || record
            .task
            .as_deref()
            .is_some_and(|task| task.to_lowercase().contains(&needle))
        || record
            .published
            .as_deref()
            .is_some_and(|url| url.to_lowercase().contains(&needle))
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

#[component]
pub fn ModelsPanel(locale: ReadSignal<Locale>) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).models);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Models.index()]);

    let (records, set_records) = signal(Vec::<ModelRecord>::new());
    let (query, set_query) = signal(String::new());
    let (import_path, set_import_path) = signal(String::new());
    let (selected, set_selected) = signal(Option::<ModelRecord>::None);
    let (name_edit, set_name_edit) = signal(String::new());
    let (armed, set_armed) = signal(false);

    let (remote, set_remote) = signal(false);
    let (root, set_root) = signal(String::new());
    let (uv, set_uv) = signal(String::new());
    let (host, set_host) = signal(String::new());
    let (task, set_task) = signal(String::new());
    let (checkpoint, set_checkpoint) = signal(String::new());
    let (motion_file, set_motion_file) = signal(String::new());
    let (wandb, set_wandb) = signal(String::new());
    let (output, set_output) = signal(String::new());
    let (exporting, set_exporting) = signal(false);

    let (pub_root, set_pub_root) = signal(String::new());
    let (pub_uv, set_pub_uv) = signal(String::new());
    let (pub_repo, set_pub_repo) = signal(String::new());
    let (pub_kind, set_pub_kind) = signal(PublishKind::Perpetual);
    let (pub_duration, set_pub_duration) = signal(String::new());
    let (publishing, set_publishing) = signal(false);

    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);

    let refresh = move || {
        spawn_local(async move {
            match api::models_list(None).await {
                Ok(list) => set_records.set(list),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };
    refresh();

    let choose = move |record: ModelRecord| {
        set_name_edit.set(record.name.clone());
        set_armed.set(false);
        set_task.set(record.task.clone().unwrap_or_default());
        set_checkpoint.set(String::new());
        set_selected.set(Some(record));
    };

    let import = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        set_busy.set(true);
        let path = import_path.get();
        spawn_local(async move {
            match api::model_import(path).await {
                Ok(record) => {
                    set_import_path.set(String::new());
                    if let Ok(list) = api::models_list(None).await {
                        set_records.set(list);
                    }
                    choose(record);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_busy.set(false);
        });
    };

    let rename = move |_| {
        let Some(record) = selected.get() else {
            return;
        };
        set_error.set(None);
        let name = name_edit.get();
        spawn_local(async move {
            match api::model_rename(record.id.clone(), name).await {
                Ok(updated) => {
                    set_selected.set(Some(updated));
                    refresh();
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let delete = move |_| {
        let Some(record) = selected.get() else {
            return;
        };
        if !armed.get() {
            set_armed.set(true);
            return;
        }
        set_armed.set(false);
        set_error.set(None);
        spawn_local(async move {
            match api::model_delete(record.id.clone()).await {
                Ok(()) => {
                    set_selected.set(None);
                    refresh();
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let export = move |_| {
        if exporting.get() {
            return;
        }
        set_error.set(None);
        set_exporting.set(true);
        let picked = selected
            .get()
            .filter(|model| model.kind == ModelKind::Checkpoint);
        let mut request = ExportRequest {
            target: target_of(remote.get(), &uv.get(), &root.get(), &host.get()),
            task: task.get(),
            checkpoint: checkpoint.get(),
            wandb_run_path: blank(wandb.get()),
            save_path: blank(output.get()),
            motion_file: blank(motion_file.get()),
        };
        spawn_local(async move {
            if request.checkpoint.trim().is_empty()
                && request.wandb_run_path.is_none()
                && matches!(request.target, TrainingTarget::Local { .. })
                && let Some(model) = picked
            {
                match api::model_path(model.id).await {
                    Ok(path) => request.checkpoint = path,
                    Err(error) => {
                        set_error.set(Some(error.coded()));
                        set_exporting.set(false);
                        return;
                    }
                }
            }
            match api::model_export(request).await {
                Ok(record) => {
                    if let Ok(list) = api::models_list(None).await {
                        set_records.set(list);
                    }
                    choose(record);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_exporting.set(false);
        });
    };

    let publish = move |_| {
        if publishing.get() {
            return;
        }
        let Some(record) = selected.get() else {
            return;
        };
        set_error.set(None);
        let duration = pub_duration.get().trim().parse::<f64>().ok();
        let request = PublishRequest {
            root: pub_root.get(),
            uv: if pub_uv.get().trim().is_empty() {
                "uv".to_owned()
            } else {
                pub_uv.get()
            },
            id: record.id.clone(),
            repo: pub_repo.get(),
            kind: pub_kind.get(),
            duration_s: duration,
        };
        set_publishing.set(true);
        spawn_local(async move {
            match api::model_publish(request).await {
                Ok(updated) => {
                    set_selected.set(Some(updated));
                    refresh();
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_publishing.set(false);
        });
    };

    view! {
        <section class="panel">
            <div class="panel-head">
                <span class="kicker">{Panel::Models.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <div class="connect-grid">
                <div class="card connect-form">
                    <div class="card-head">
                        <h2>{move || copy.get().library}</h2>
                        <button type="button" class="ghost" on:click=move |_| refresh()>
                            {move || copy.get().refresh}
                        </button>
                    </div>
                    <form on:submit=move |event: leptos::ev::SubmitEvent| {
                        event.prevent_default();
                        import(());
                    }>
                        <div class="field-row">
                            <label class="field">
                                <span>{move || copy.get().path}</span>
                                <input
                                    type="text"
                                    prop:value=move || import_path.get()
                                    placeholder=move || copy.get().path_hint
                                    on:input=move |event| set_import_path.set(event_target_value(&event))
                                />
                            </label>
                            <button type="submit" class="primary" disabled=move || busy.get()>
                                {move || if busy.get() { copy.get().importing } else { copy.get().import }}
                            </button>
                        </div>
                    </form>
                    <label class="field">
                        <span>{move || copy.get().search}</span>
                        <input
                            type="text"
                            prop:value=move || query.get()
                            placeholder=move || copy.get().search_hint
                            on:input=move |event| set_query.set(event_target_value(&event))
                        />
                    </label>

                    {move || {
                        let text = copy.get();
                        let needle = query.get();
                        let visible: Vec<ModelRecord> = records
                            .get()
                            .into_iter()
                            .filter(|record| matches_query(record, &needle))
                            .collect();
                        if visible.is_empty() {
                            let message = if records.get().is_empty() { text.empty } else { text.no_results };
                            return view! { <p class="note">{message}</p> }.into_any();
                        }
                        view! {
                            <div class="model-list">
                                {visible
                                    .into_iter()
                                    .map(|record| {
                                        let current = record.clone();
                                        let active = move || selected.get().is_some_and(|picked| picked.id == current.id);
                                        view! {
                                            <button
                                                type="button"
                                                class="model-row"
                                                class:active=active
                                                on:click=move |_| choose(record.clone())
                                            >
                                                <span class="model-name">{record.name.clone()}</span>
                                                <span class="model-meta">
                                                    {kind_label(record.kind, &text)}
                                                    " · "
                                                    {contract_label(&record)}
                                                </span>
                                                <span class="model-hash">{short_hash(&record.sha256)}</span>
                                            </button>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }.into_any()
                    }}

                    {move || error.get().map(|message| view! {
                        <p class="error-banner" role="alert">{message}</p>
                    })}
                </div>

                <aside class="card session-card">
                    <div class="card-head">
                        <h2>{move || copy.get().details}</h2>
                    </div>
                    {move || match selected.get() {
                        Some(record) => {
                            let text = copy.get();
                            let fields = vec![
                                (text.name, record.name.clone()),
                                (text.kind, kind_label(record.kind, &text).to_owned()),
                                (text.contract, contract_label(&record)),
                                (text.bytes, size(record.bytes)),
                                (text.origin, origin_label(record.origin, &text).to_owned()),
                                (text.task, record.task.clone().unwrap_or_else(|| "—".to_owned())),
                                (text.sha256, record.sha256.clone()),
                                (text.published, record.published.clone().unwrap_or_else(|| "—".to_owned())),
                            ];
                            view! {
                                {facts(fields)}
                                <div class="field-row">
                                    <label class="field">
                                        <span>{text.name}</span>
                                        <input
                                            type="text"
                                            prop:value=move || name_edit.get()
                                            on:input=move |event| set_name_edit.set(event_target_value(&event))
                                        />
                                    </label>
                                    <button type="button" class="ghost" on:click=rename>
                                        {text.save}
                                    </button>
                                </div>
                                <div class="form-actions">
                                    <button type="button" class="secondary" on:click=delete>
                                        {move || if armed.get() { copy.get().confirm_delete } else { copy.get().delete }}
                                    </button>
                                    {move || armed.get().then(|| view! {
                                        <button type="button" class="ghost" on:click=move |_| set_armed.set(false)>
                                            {move || copy.get().cancel}
                                        </button>
                                    })}
                                </div>
                            }.into_any()
                        }
                        None => view! {
                            <p class="note">{move || copy.get().none_selected}</p>
                        }.into_any(),
                    }}
                </aside>
            </div>

            <div class="connect-grid">
                <form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    export(());
                }>
                    <div class="card-head">
                        <h2>{move || copy.get().export_title}</h2>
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
                            <input
                                type="text"
                                prop:value=move || task.get()
                                on:input=move |event| set_task.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().checkpoint}</span>
                            <input
                                type="text"
                                prop:value=move || checkpoint.get()
                                placeholder=move || copy.get().checkpoint_hint
                                on:input=move |event| set_checkpoint.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field"><span>{move || locale.get().pick("保存位置", "Save location")}</span>
                            <input type="text" placeholder="/path/to/policy.onnx" prop:value=move || output.get() on:input=move |ev| set_output.set(event_target_value(&ev)) />
                        </label>
                        <details><summary>{move || locale.get().pick("高级选项", "Advanced options")}</summary>
                        <label class="field"><span>{move || locale.get().pick("或 W&B 运行路径", "Or W&B run path")}</span>
                            <input type="text" placeholder="entity/project/run_id" prop:value=move || wandb.get() on:input=move |ev| set_wandb.set(event_target_value(&ev)) />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().motion_file}</span>
                            <input
                                type="text"
                                prop:value=move || motion_file.get()
                                placeholder=move || copy.get().motion_file_hint
                                on:input=move |event| set_motion_file.set(event_target_value(&event))
                            />
                        </label>
                        </details>
                    </div>
                    <div class="form-actions">
                        <button
                            type="submit"
                            class="primary"
                            disabled=move || exporting.get()
                        >
                            {move || if exporting.get() { copy.get().exporting } else { copy.get().export }}
                        </button>
                    </div>
                </form>

                <form class="card session-card" on:submit=move |event: leptos::ev::SubmitEvent| {
                    event.prevent_default();
                    publish(());
                }>
                    <div class="card-head">
                        <h2>{move || copy.get().publish_title}</h2>
                    </div>
                    <div class="fields train-fields">
                        <label class="field">
                            <span>{move || copy.get().root}</span>
                            <input
                                type="text"
                                prop:value=move || pub_root.get()
                                placeholder=move || copy.get().root_hint
                                on:input=move |event| set_pub_root.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().uv}</span>
                            <input
                                type="text"
                                prop:value=move || pub_uv.get()
                                placeholder=move || copy.get().uv_hint
                                on:input=move |event| set_pub_uv.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().repo}</span>
                            <input
                                type="text"
                                prop:value=move || pub_repo.get()
                                placeholder=move || copy.get().repo_hint
                                on:input=move |event| set_pub_repo.set(event_target_value(&event))
                            />
                        </label>
                        <div class="field-row">
                            <label class="field">
                                <span>{move || copy.get().kind}</span>
                                <select on:change=move |event| {
                                    set_pub_kind.set(match event_target_value(&event).as_str() {
                                        "episodic" => PublishKind::Episodic,
                                        _ => PublishKind::Perpetual,
                                    });
                                }>
                                    <option value="perpetual" selected=move || pub_kind.get() == PublishKind::Perpetual>
                                        {move || copy.get().perpetual}
                                    </option>
                                    <option value="episodic" selected=move || pub_kind.get() == PublishKind::Episodic>
                                        {move || copy.get().episodic}
                                    </option>
                                </select>
                            </label>
                            <label class="field">
                                <span>{move || copy.get().duration}</span>
                                <input
                                    type="number"
                                    prop:value=move || pub_duration.get()
                                    on:input=move |event| set_pub_duration.set(event_target_value(&event))
                                />
                            </label>
                        </div>
                    </div>
                    <div class="form-actions">
                        <button
                            type="submit"
                            class="primary"
                            disabled=move || publishing.get() || selected.get().is_none()
                        >
                            {move || if publishing.get() { copy.get().publishing } else { copy.get().publish }}
                        </button>
                    </div>
                </form>
            </div>
        </section>
    }
}
