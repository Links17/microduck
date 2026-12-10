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
use crate::viewer::SlotText;
use crate::widgets::facts;
use studio_core::domain::{ModelFileChoice, ModelSlot};

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn filename(record: &ModelRecord) -> &str {
    &record.file
}

fn format_label(kind: ModelKind) -> &'static str {
    match kind {
        ModelKind::Checkpoint => "PT",
        ModelKind::Onnx => "ONNX",
    }
}

fn origin_label(origin: ModelOrigin, text: &ModelsText) -> &'static str {
    match origin {
        ModelOrigin::Imported => text.import,
        ModelOrigin::Exported => text.export,
        ModelOrigin::Fetched => text.fetched,
    }
}

fn registered_at(millis: u64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(millis as f64));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    )
}

fn registered_time(millis: u64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(millis as f64));
    format!(
        "{}:{:02}.{:03}",
        registered_at(millis),
        date.get_seconds(),
        date.get_milliseconds()
    )
}

fn export_task_text(id: &str, locale: Locale) -> (&str, &str) {
    let (name, description) = match id {
        "Mjlab-BallKick-Left-Flat-Wonderduck" => (
            locale.pick("左脚踢球", "Left kick"),
            locale.pick("使用左脚完成踢球", "Kick the ball with the left foot"),
        ),
        "Mjlab-BallKick-Right-Flat-Wonderduck" => (
            locale.pick("右脚踢球", "Right kick"),
            locale.pick("使用右脚完成踢球", "Kick the ball with the right foot"),
        ),
        "Mjlab-GroundPick-Flat-Wonderduck" => (
            locale.pick("啄取", "Ground pick"),
            locale.pick(
                "低头啄取地面物体",
                "Lower the head to pick up an object on the ground",
            ),
        ),
        "Mjlab-SitStand-Flat-Wonderduck" => (
            locale.pick("坐下 / 起立", "Sit / stand"),
            locale.pick("切换坐姿与站姿", "Switch between sitting and standing"),
        ),
        "Mjlab-StandUp-Flat-Wonderduck" => (
            locale.pick("站立", "Stand"),
            locale.pick("保持站立与恢复平衡", "Remain standing and recover balance"),
        ),
        "Mjlab-Velocity-Flat-Wonderduck" => (
            locale.pick("行走", "Walking"),
            locale.pick("前进、侧移与转向", "Move forward, sideways, and turn"),
        ),
        _ => (id, id),
    };
    (name, description)
}

fn slot_options(locale: Locale) -> Vec<(String, String)> {
    ModelSlot::ALL
        .into_iter()
        .map(|slot| {
            (
                slot.index().to_string(),
                slot.name(&catalog(locale).simulate).to_owned(),
            )
        })
        .collect()
}

#[component]
fn ModelSelect(
    label: &'static str,
    options: Vec<(String, String)>,
    value: Signal<String>,
    on_select: Callback<String>,
    #[prop(optional_no_strip)] placeholder: Option<&'static str>,
) -> impl IntoView {
    let (expanded, set_expanded) = signal(false);
    let disabled = options.is_empty();
    let choices = options.clone();
    let escape =
        leptos::leptos_dom::helpers::window_event_listener(leptos::ev::keydown, move |event| {
            if expanded.get_untracked() && matches!(event.key().as_str(), "Escape" | "Tab") {
                set_expanded.set(false);
            }
        });
    on_cleanup(move || escape.remove());
    view! {
        <div class="model-select">
            <select aria-label=label disabled=disabled aria-expanded=move ||expanded.get().to_string()
                on:mousedown=move |ev|{ev.prevent_default();set_expanded.set(true);}
                on:change=move |ev|on_select.run(event_target_value(&ev))>
                {placeholder.map(|text|view!{<option value="" disabled selected=move ||value.get().is_empty()>{text}</option>})}
                {options.into_iter().map(|(id,title)|{
                    let current=id.clone();
                    view!{<option value=id selected=move ||value.get()==current>{title}</option>}
                }).collect_view()}
            </select>
            {move ||expanded.get().then(||view!{
                <button type="button" class="task-menu-dismiss" aria-label=label tabindex="-1" on:click=move |_|set_expanded.set(false)></button>
                <div class="export-task-menu" role="listbox" aria-label=label>
                    {choices.iter().map(|(id,title)| {
                        let current=id.clone();let choice=id.clone();let text=title.clone();
                        view!{<button type="button" role="option" aria-selected=move ||(current==value.get()).to_string() on:click=move |_|{set_expanded.set(false);on_select.run(choice.clone());}>{text}</button>}
                    }).collect_view()}
                </div>
            })}
        </div>
    }
}

fn matches_query(record: &ModelRecord, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || record.name.to_lowercase().contains(&needle)
        || filename(record).to_lowercase().contains(&needle)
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

#[derive(Clone, Copy, PartialEq)]
enum ModelDialog {
    Import,
    Export,
    Publish,
    Rename,
    Remove,
}

#[component]
pub fn ModelsPanel(locale: ReadSignal<Locale>, set_panel: WriteSignal<Panel>) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).models);
    let sheet = Memo::new(move |_| catalog(locale.get()).panels[Panel::Models.index()]);

    let (dialog, set_dialog) = signal(None::<ModelDialog>);
    let (records, set_records) = signal(Vec::<ModelRecord>::new());
    let (query, set_query) = signal(String::new());
    let (import_name, set_import_name) = signal(String::new());
    let (slot, set_slot) = signal(None::<ModelSlot>);
    let (import_path, set_import_path) = signal(String::new());
    let (selected, set_selected) = signal(Option::<ModelRecord>::None);
    let selected_id =
        Memo::new(move |_| selected.with(|record| record.as_ref().map(|m| m.id.clone())));
    let selected_path = LocalResource::new(move || {
        let id = selected_id.get();
        async move {
            match id {
                Some(id) => api::model_path(id).await.ok(),
                None => None,
            }
        }
    });
    let (files_open, set_files_open) = signal(false);
    let (name_edit, set_name_edit) = signal(String::new());

    let (prepare, set_prepare) = signal(false);
    let (installing, set_installing) = signal(false);
    let (paused, set_paused) = signal(false);
    let (percent, set_percent) = signal(Some(0u8));
    Effect::new(move |_| {
        if installing.get()
            && let Ok(timer) = leptos::leptos_dom::helpers::set_interval(
                move || {
                    spawn_local(async move {
                        if let Ok(value) = api::export_runtime_progress().await
                            && installing.get_untracked()
                        {
                            set_percent.set(value);
                        }
                    });
                },
                std::time::Duration::from_millis(350),
            )
        {
            on_cleanup(move || timer.clear());
        }
    });
    let (install_location, set_install_location) = signal(String::new());
    let (install_error, set_install_error) = signal(None::<String>);
    let (edit_runtime, set_edit_runtime) = signal(false);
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
    Effect::new(move |_| {
        if dialog.get() == Some(ModelDialog::Import)
            && error.get().is_some()
            && let Ok(timer) = leptos::leptos_dom::helpers::set_timeout(
                move || set_error.set(None),
                std::time::Duration::from_secs(4),
            )
        {
            on_cleanup(move || timer.clear());
        }
    });

    let (tasks, set_tasks) = signal(Vec::<String>::new());
    let (candidates, set_candidates) = signal(None::<Vec<String>>);
    let load_project = move |project: String| {
        set_root.set(project.clone());
        set_tasks.set(Vec::new());
        set_candidates.set(None);
        spawn_local(async move {
            if let Ok(list) = api::model_project_tasks(project.clone()).await
                && root.get_untracked() == project
            {
                if !list.contains(&task.get_untracked())
                    && let Some(first) = list.first()
                {
                    set_task.set(first.clone());
                }
                set_tasks.set(list);
            }
        });
    };
    spawn_local(async move {
        if let Ok(defaults) = api::viewer_defaults().await
            && let Some(project) = defaults.project
            && root.get_untracked().is_empty()
        {
            load_project(project);
        }
    });
    let browse = move |kind, field: WriteSignal<String>| {
        spawn_local(async move {
            match api::model_choose_file(kind).await {
                Ok(Some(path)) if matches!(kind, ModelFileChoice::Project) => load_project(path),
                Ok(Some(path)) => field.set(path),
                Ok(None) => (),
                Err(e) => set_error.set(Some(e.coded())),
            }
        })
    };
    let handoff = expect_context::<RwSignal<Option<ModelRecord>>>();
    let navigate = move |model, destination| {
        handoff.set(Some(model));
        set_panel.set(destination);
    };
    let (deploy_export, set_deploy_export) = signal(false);
    let open = move |which| {
        set_error.set(None);
        set_deploy_export.set(false);
        if which == ModelDialog::Rename
            && let Some(record) = selected.get_untracked()
        {
            set_name_edit.set(record.name);
        }
        set_dialog.set(Some(which));
    };
    let choose = move |record: ModelRecord| {
        set_name_edit.set(record.name.clone());
        let inferred = record.slot.and_then(|slot| {
            tasks
                .get_untracked()
                .into_iter()
                .find(|task| slot.matches(task))
        });
        if let Some(id) = record
            .task
            .clone()
            .or(inferred)
            .or_else(|| tasks.get_untracked().first().cloned())
        {
            set_task.set(id);
        }
        set_checkpoint.set(String::new());
        set_selected.set(Some(record));
    };

    let refresh = move || {
        spawn_local(async move {
            match api::models_list(None).await {
                Ok(list) => {
                    if selected.get_untracked().is_none()
                        && let Some(first) = list.first()
                    {
                        choose(first.clone());
                    }
                    set_records.set(list);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };
    refresh();

    let import = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        let path = import_path.get();
        if path.trim().is_empty() {
            set_error.set(Some(
                locale
                    .get()
                    .pick(
                        "请输入模型文件的绝对路径。",
                        "Enter the absolute path to the model file.",
                    )
                    .to_owned(),
            ));
            return;
        }
        set_busy.set(true);
        let label = blank(import_name.get());
        let picked_slot = slot.get();
        spawn_local(async move {
            match api::model_import(path, label, picked_slot).await {
                Ok(record) => {
                    set_import_path.set(String::new());
                    set_import_name.set(String::new());
                    set_slot.set(None);
                    if let Ok(list) = api::models_list(None).await {
                        set_records.set(list);
                    }
                    choose(record);
                    set_dialog.set(None);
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
                    set_dialog.set(None);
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
        set_error.set(None);
        spawn_local(async move {
            match api::model_delete(record.id.clone()).await {
                Ok(()) => {
                    if let Err(message) = crate::actions::remove(&record.id) {
                        set_error.set(Some(message));
                    }
                    set_selected.set(None);
                    set_dialog.set(None);
                    refresh();
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let prepare_export = move || {
        set_install_error.set(None);
        set_prepare.set(true);
        if install_location.get_untracked().is_empty() {
            spawn_local(async move {
                match api::export_runtime_folder().await {
                    Ok(folder) if install_location.get_untracked().is_empty() => {
                        set_install_location.set(folder)
                    }
                    Ok(_) => (),
                    Err(e) => set_install_error.set(Some(e.coded())),
                }
            });
        }
    };
    let install_export = move |_| {
        if installing.get_untracked() {
            return;
        }
        set_installing.set(true);
        set_paused.set(false);
        set_percent.set(Some(0));
        set_install_error.set(None);
        let folder = install_location.get_untracked();
        spawn_local(async move {
            match api::export_runtime_install(folder).await {
                Ok(None) => set_paused.set(true),
                Ok(Some(project)) => {
                    load_project(project);
                    set_prepare.set(false);
                }
                Err(e) => set_install_error.set(Some(e.coded())),
            }
            set_installing.set(false);
        });
    };
    let export = move |_| {
        if exporting.get() {
            return;
        }
        set_error.set(None);
        if !remote.get() && tasks.get().is_empty() {
            prepare_export();
            return;
        }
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
                    if deploy_export.get_untracked() {
                        navigate(record, Panel::Deploy);
                    } else {
                        choose(record);
                    }
                    set_dialog.set(None);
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
                    set_dialog.set(None);
                    refresh();
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_publishing.set(false);
        });
    };

    view! {
            <section class="panel models-panel">
                <div class="model-toolbar">
                    <h1>{move || sheet.get().name}</h1>
                    <button class="secondary" on:click=move |_| open(ModelDialog::Export)><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 4h9l4 4v12H6v-5m5-8 3 3-3 3m-7-3h10"/></svg>{move || copy.get().export_title}</button>
                    <button class="primary" on:click=move |_| open(ModelDialog::Import)><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>{move || copy.get().import_title}</button>
                </div>
                <div class="model-columns">
                    <div class="card model-sidebar">
                        <label class="field model-search">
                            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/></svg>
                            <input
                                type="text"
                                prop:value=move || query.get()
                                aria-label=move || copy.get().search placeholder=move || locale.get().pick("搜索模型","Search models")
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
                                let message = if records.get().is_empty() { locale.get().pick("暂无模型","No models") } else { text.no_results };
                                return view! { <p class="model-list-empty">{message}</p> }.into_any();
                            }
                            view! {
                                <div class="model-list">
                                    {visible
                                        .into_iter()
                                        .map(|record| {
                                            let current = record.clone();
                                            let remove_record = record.clone();
                                            let publish_record = record.clone();
                                            let active = move || selected.get().is_some_and(|picked| picked.id == current.id);
                                            view! {
                                                <div class="model-list-item"><button
                                                    type="button"
                                                    class="model-row"
                                                    class:active=active
                                                    on:contextmenu=move |event| {
                                                        if publish_record.kind == ModelKind::Onnx {
                                                            event.prevent_default();
                                                            choose(publish_record.clone());
                                                            open(ModelDialog::Publish);
                                                        }
                                                    }
                                                    on:click=move |_| choose(record.clone())
                                                >
                                                    <span class="model-name">{record.name.clone()}</span>
                                                    <span class="model-format">{format_label(record.kind)}</span>
                                                    <span class="model-meta">{filename(&record).to_owned()}</span>
                                                    <span class="model-hash">{move || locale.get().pick("添加于 ", "Added ")}{registered_at(record.imported_at)}</span>
                                                </button>
                                                <button class="model-row-remove" aria-label=move || locale.get().pick("移除记录","Remove record") on:click=move |_| {choose(remove_record.clone()); open(ModelDialog::Remove);}>
                                                    <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h16M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7"/></svg>
                                                </button></div>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            }.into_any()
                        }}

                        {move || error.get().map(|message| view! {
                            <p class="error-banner" role="alert" hidden=move || dialog.get().is_some()>{message}</p>
                        })}
                    </div>

                    <aside class="model-detail">

                        {move || match selected.get() {
                            Some(record) => {
                                let text = copy.get();
                                let is_checkpoint=record.kind==ModelKind::Checkpoint;
                                let managed_job=studio_core::cloud::origin_job(record.source.as_deref()).map(str::to_owned);
                                let mut simulation=record.clone();
                                if is_checkpoint && simulation.task.is_none() {simulation.task=blank(task.get());}let deployment=record.clone();let training=record.clone();
                                let file=filename(&record).to_owned();
                                let mut info=vec![
                                    (locale.get().pick("格式","Format"), format_label(record.kind).to_owned()),
                                    (text.origin,origin_label(record.origin,&text).to_owned()),
                                    (locale.get().pick("文件","File"),file),
                                ];
                                if let Some(source)=record.source.as_ref().filter(|source|source.starts_with("SenseCraft GPU ")){
                                    info.push((locale.get().pick("训练来源","Training lineage"),source.clone()));
                                }
                                let id=record.id.clone();
                                view! {
                                    <h2>{record.name.clone()}</h2>{facts(info)}
                                    {(!is_checkpoint).then(|| {
                                        let id=record.id.clone();let assignment=record.slot;
                                        let placeholder=assignment.is_none().then(||locale.get().pick("未分类，请指定槽位","Unclassified — choose a slot"));
                                        view!{<div class="field"><span>{move ||locale.get().pick("模型槽位","Model slot")}</span>
                                            <ModelSelect label=locale.get().pick("模型槽位","Model slot") options=slot_options(locale.get()) value=Signal::derive(move ||assignment.map(|s|s.index().to_string()).unwrap_or_default()) placeholder=placeholder on_select=Callback::new(move |v:String| {
                                                let Some(slot)=v.parse::<usize>().ok().and_then(|i|ModelSlot::ALL.get(i).copied()) else{return;};
                                                let id=id.clone();
                                                spawn_local(async move {match api::model_set_slot(id.clone(),slot).await {
                                                    Ok(updated)=>{ if selected.get_untracked().is_some_and(|m|m.id==id){choose(updated);}refresh();},
                                                    Err(e)=>set_error.set(Some(e.coded())),
                                                }});
                                            }) />
                                        </div>}
                                    })}
                                    <details open=move || files_open.get()><summary on:click=move |event| {event.prevent_default();set_files_open.update(|open| *open = !*open);}>{move || locale.get().pick("文件详情","File details")}</summary><p>{move || selected_path.get().flatten().unwrap_or_default()}</p><p>{move || locale.get().pick("登记时间 ","Registered ")}{registered_time(record.imported_at)}</p>
                                        <button class="ghost" on:click=move |_| {
                                            let id=id.clone();
                                            spawn_local(async move {
                                                match api::model_path(id).await {
                                                    Ok(path) => if let Some(window)=web_sys::window() && wasm_bindgen_futures::JsFuture::from(window.navigator().clipboard().write_text(&path)).await.is_err() {set_error.set(Some(locale.get().pick("未能复制路径","Could not copy path").to_owned()));},
                                                    Err(e)=>set_error.set(Some(e.coded())),
                                                }
                                            });
                                        }>{move || locale.get().pick("复制路径","Copy path")}</button>

                                    </details>
                                    {(!is_checkpoint).then(|| view!{<crate::actions::ActionSettings model=record.clone() locale=locale />})}
                                    <div class="form-actions">
                                        <button type="button" class="ghost" on:click=move |_| open(ModelDialog::Rename)>{text.rename}</button>
                                        <button type="button" class="ghost" on:click=move |_| open(ModelDialog::Remove)>{move || locale.get().pick("移除记录","Remove record")}</button>
                                        {is_checkpoint.then(|| view!{
                                            <button type="button" class="secondary" on:click=move |_| navigate(training.clone(),Panel::Train)>{move || locale.get().pick("继续训练","Continue training")}</button>
                                            <button type="button" class="secondary" on:click=move |_| open(ModelDialog::Export)>{text.export_title}</button>
                                        })}
                                        <button type="button" class="secondary" on:click=move |_| {
                                            if is_checkpoint {open(ModelDialog::Export);set_deploy_export.set(true);} else {navigate(deployment.clone(),Panel::Deploy);}
                                        }>{crate::app::panel_icon(Panel::Deploy)}{move || if is_checkpoint {locale.get().pick("导出后部署","Export and deploy")} else {locale.get().pick("部署到机器人","Deploy to robot")}}</button>
                                        <button type="button" class="primary" on:click=move |_| {
                                            if is_checkpoint && let Some(id)=managed_job.clone(){spawn_local(async move{
                                                match crate::gpu::companion_policy(id).await{
                                                    Ok(policy)=>navigate(policy,Panel::Simulate),Err(e)=>set_error.set(Some(e.coded()))
                                                }
                                            });}else{navigate(simulation.clone(),Panel::Simulate);}
                                        }>{crate::app::panel_icon(Panel::Simulate)}{move || if is_checkpoint {locale.get().pick("Checkpoint 仿真","Checkpoint simulation")}else{locale.get().pick("启动仿真","Start simulation")}}</button>
                                    </div>
                                }.into_any()
                            }
                            None => view! {
                                <div class="model-empty">{crate::app::panel_icon(Panel::Models)}<strong>{move || locale.get().pick("暂无模型","No models")}</strong><p>{move || locale.get().pick("导入检查点或 ONNX 模型。","Import a checkpoint or an ONNX model.")}</p></div>
                            }.into_any(),
                        }}
                    </aside>
                </div>


            {move || match dialog.get() {
                Some(which @ (ModelDialog::Rename|ModelDialog::Remove)) => selected.get().map(|record|view! {
                    <div class="modal-backdrop"><div role="dialog" aria-modal="true" class="modal-panel model-dialog model-record-dialog">
                        <h2>{if which==ModelDialog::Rename {locale.get().pick("重命名模型记录","Rename model record")} else {locale.get().pick("删除模型","Delete model")}}</h2>
                        {if which==ModelDialog::Rename {view!{
                            <label class="field"><span>{locale.get().pick("新模型名称","New model name")}</span><input aria-label=move || copy.get().name prop:value=move || name_edit.get() on:input=move |ev|set_name_edit.set(event_target_value(&ev)) /></label>
                        }.into_any()} else {view!{<p>{locale.get().pick("模型：","Model: ")}{record.name}</p><p>{locale.get().pick("文件：","File: ")}{record.source.unwrap_or(record.file)}</p><p>{locale.get().pick("原始文件会保留。","The original file will be kept.")}</p>}.into_any()}}
                        <div class="form-actions"><button class="ghost" on:click=move |_|set_dialog.set(None)>{move || copy.get().cancel}</button>
                            <button class="primary" on:click=move |event| if which==ModelDialog::Rename {rename(event)} else {delete(event)}>{if which==ModelDialog::Rename {locale.get().pick("保存名称","Save name")} else {locale.get().pick("确认删除","Confirm deletion")}}</button>
                        </div>
                        {move || error.get().map(|message|view!{<p role="alert">{message}</p>})}
                    </div></div>
                }),
                _=>None,
            }}
                {move || (dialog.get()==Some(ModelDialog::Import)).then(|| view! {
                    <div class="modal-backdrop model-backdrop"><div role="dialog" aria-modal="true" aria-label=move || copy.get().import_title class="modal-panel model-dialog model-import-dialog">
                        <h2>{move || copy.get().import_title}</h2>
                        <form on:submit=move |event: leptos::ev::SubmitEvent| {
                            event.prevent_default();
                            import(());
                        }>
                            <label class="field"><span>{move || locale.get().pick("模型名称","Model name")}</span>
                                <input prop:value=move || import_name.get() placeholder=move || locale.get().pick("留空使用文件名", "Leave blank to use the filename") on:input=move |ev| set_import_name.set(event_target_value(&ev)) />
                            </label>
                            <div class="field"><span>{move || locale.get().pick("模型槽位", "Model slot")}</span>
                                {move || {
                                    let mut options=slot_options(locale.get());
                                    options.insert(0,(String::new(),locale.get().pick("自动识别","Auto-detect").to_owned()));
                                    view!{<ModelSelect label=locale.get().pick("模型槽位","Model slot") options=options value=Signal::derive(move ||slot.get().map(|s|s.index().to_string()).unwrap_or_default()) on_select=Callback::new(move |v:String|set_slot.set(v.parse::<usize>().ok().and_then(|i|ModelSlot::ALL.get(i).copied()))) />}
                                }}
                            </div>
                            <div class="model-file-picker">
                                <label class="field">
                                    <span>{move || locale.get().pick("本地模型文件路径","Local model file path")}</span>
                                    <input
                                        type="text"
                                        prop:value=move || import_path.get()
                                        placeholder=move || locale.get().pick("选择 .pt 或 .onnx 文件","Choose a .pt or .onnx file")
                                        on:input=move |event| set_import_path.set(event_target_value(&event))
                                    />
                                </label>
                                <button type="button" class="folder-picker" aria-label=move || locale.get().pick("浏览","Browse") on:click=move |_| browse(ModelFileChoice::Import,set_import_path)>{folder_icon()}</button>
                            </div>
                            <button type="button" class="copy-model-path" on:click=move |_| {
                                let path = import_path.get();
                                if let Some(w) = web_sys::window() { spawn_local(async move {
                                    if wasm_bindgen_futures::JsFuture::from(w.navigator().clipboard().write_text(&path)).await.is_err() {
                                        set_error.set(Some(locale.get().pick("未能复制路径","Could not copy path").to_owned()));
                                    }
                                }); }
                            }>{move || locale.get().pick("复制输入路径","Copy input path")}</button>
                            <p class="model-trust-note">{move || locale.get().pick("请导入可信文件，并保留模型目录及关联文件。","Import trusted files and keep the model directory and associated files.")}</p>
                            <div class="form-actions"><button type="button" class="ghost" on:click=move |_| set_dialog.set(None)>{move || copy.get().cancel}</button>
                                <button type="submit" class="primary" disabled=move || busy.get()>
                                    <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M4 12h15m-7-7 7 7-7 7"/></svg>{move || if busy.get() { copy.get().importing } else { copy.get().import }}
                                </button>                        </div>
                        </form>{move || error.get().map(|message| view! { <p role="alert" class="model-import-toast"><span aria-hidden="true">"ⓘ"</span>{message}</p> })}
                    </div></div>
                })}
                {move || (dialog.get()==Some(ModelDialog::Export)).then(|| view! {
                    <div class="modal-backdrop model-backdrop"><div role="dialog" aria-modal="true" aria-label=move || copy.get().export_title class="modal-panel model-dialog model-export-dialog" inert=move || prepare.get()>
                    <form class="card connect-form" on:submit=move |event: leptos::ev::SubmitEvent| {
                        event.prevent_default();
                        export(());
                    }>
                        <div class="card-head">
                            <h2>{move || copy.get().export_title}</h2>
                        </div>
                        <div class="fields train-fields">
                            <label class="field model-file-picker">
                                <span>{move || locale.get().pick("本地 checkpoint","Local checkpoint")}</span>
                                <input
                                    type="text"
                                    prop:value=move || checkpoint.get()
                                    placeholder=move || locale.get().pick("选择 .pt 文件","Choose a .pt file")
                                    on:input=move |event| set_checkpoint.set(event_target_value(&event))
                                />
                            <button type="button" class="folder-picker" aria-label=move || locale.get().pick("浏览","Browse") disabled=move || remote.get() on:click=move |_| browse(ModelFileChoice::Checkpoint,set_checkpoint)>{folder_icon()}</button>
                            </label>
                            <div class="field export-task-field"><span>{move || locale.get().pick("训练任务","Training task")}</span>
                                {move || if remote.get() {
                                    view! { <input aria-label=move || locale.get().pick("训练任务","Training task") prop:value=move || task.get() on:input=move |ev| set_task.set(event_target_value(&ev)) /> }.into_any()
                                } else {
                                    let options=tasks.get().into_iter().map(|id| {
                                        let text=export_task_text(&id,locale.get()).0.to_owned();(id,text)
                                    }).collect();
                                    view!{<ModelSelect label=locale.get().pick("训练任务","Training task") options=options value=Signal::derive(move ||task.get()) on_select=Callback::new(move |v|set_task.set(v)) />}.into_any()
                                }}
                            </div>
                            {move ||if tasks.get().is_empty() {view!{<p class="model-task-note">{move ||locale.get().pick("准备运行环境后可选择训练任务。","Prepare the runtime to select a training task.")}</p>}.into_any()}else{
                                view!{<details class="export-task-info"><summary>{move ||locale.get().pick("任务详情","Task details")}</summary><p>{move ||export_task_text(&task.get(),locale.get()).1.to_owned()}</p></details>}.into_any()
                            }}
                            <label class="field model-file-picker"><span>{move || locale.get().pick("保存位置", "Save location")}</span>
                                <input type="text" placeholder=move || locale.get().pick("选择 .onnx 文件的保存位置","Choose where to save the .onnx file") prop:value=move || output.get() on:input=move |ev| set_output.set(event_target_value(&ev)) />
                            <button type="button" class="folder-picker" aria-label=move || locale.get().pick("浏览","Browse") on:click=move |_| browse(ModelFileChoice::SaveOnnx,set_output)>{folder_icon()}</button>
                            </label>
                            <details><summary>{move || locale.get().pick("高级选项", "Advanced options")}</summary>
                            <div class="model-project-actions">
                                <button type="button" class="ghost" on:click=move |_| browse(ModelFileChoice::Project,set_root)>{move || locale.get().pick("选择已有项目","Choose existing project")}</button>
                                <button type="button" class="ghost" aria-label=move || locale.get().pick("运行环境设置","Runtime settings") aria-expanded=move || edit_runtime.get().to_string() on:click=move |_| set_edit_runtime.update(|v| *v = !*v)>"⋯"</button>
                            </div>
                            <div hidden=move || !edit_runtime.get()><div class="chips">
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
                            <label class="field">
                                <span>{move || copy.get().root}</span>
                                <input
                                    type="text"
                                    prop:value=move || root.get()
                                    placeholder=move || copy.get().root_hint
                                    on:change=move |event| load_project(event_target_value(&event))
                                />
                            <button type="button" class="ghost" disabled=move || remote.get() on:click=move |_| browse(ModelFileChoice::Project,set_root)>{move || locale.get().pick("浏览","Browse")}</button>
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
                            </div>
                            <button type="button" class="secondary" disabled=move || remote.get() on:click=move |_| {
                                let project = root.get();
                                spawn_local(async move {
                                    let result=api::model_checkpoint_candidates(project.clone()).await;
                                    if project != root.get_untracked() {return;}
                                    match result {Ok(files)=>set_candidates.set(Some(files)),Err(e)=>set_error.set(Some(e.coded()))}
                                });
                            }>{move || locale.get().pick("浏览本地 checkpoint 候选","Browse local checkpoints")}</button>
                            {move || candidates.get().map(|files| {
                                if files.is_empty() { return view! {<p>{move || locale.get().pick("暂无检查点","No checkpoints")}</p>}.into_any(); }
                                view!{ <ul>{files.into_iter().map(|file|{
                                    let path=file.clone();
                                    view!{<li><button type="button" class="ghost" on:click=move |_| {set_checkpoint.set(path.clone()); set_candidates.set(None);}>{file}</button></li>}
                                }).collect_view()}</ul> }.into_any()
                            })}
                            <label class="field"><span>{move || locale.get().pick("或 W&B 运行路径", "Or W&B run path")}</span>
                                <input type="text" placeholder="entity/project/run_id" prop:value=move || wandb.get() on:input=move |ev| set_wandb.set(event_target_value(&ev)) />
                            </label>
                            <label class="field model-file-picker">
                                <span>{move || locale.get().pick("动作数据文件（可选，.npz）","Motion data file (optional, .npz)")}</span>
                                <input
                                    type="text"
                                    prop:value=move || motion_file.get()
                                    on:input=move |event| set_motion_file.set(event_target_value(&event))
                                />
                            <button type="button" class="folder-picker" aria-label=move || locale.get().pick("浏览","Browse") disabled=move || remote.get() on:click=move |_| browse(ModelFileChoice::Motion,set_motion_file)>{folder_icon()}</button>
                            </label>
                            </details>
                        </div>
                        <div class="form-actions"><button type="button" class="ghost" on:click=move |_| set_dialog.set(None)>{move || copy.get().cancel}</button>
                            <button
                                type="submit"
                                class="primary"
                                disabled=move || exporting.get()
                            >
                                <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M4 12h15m-7-7 7 7-7 7"/></svg>{move || if exporting.get() { copy.get().exporting } else if tasks.get().is_empty() && !remote.get() { locale.get().pick("准备导出环境","Prepare export environment") } else { copy.get().export }}
                            </button>
                        </div>
                    </form>

    {move || error.get().map(|message| view! { <p role="alert" class="error-banner">{message}</p> })}
                    </div></div>
                })}
                {move || prepare.get().then(|| view! {
                    <div class="modal-backdrop model-backdrop runtime-backdrop">
                        <section role="dialog" aria-modal="true" aria-label=move || locale.get().pick("准备本机仿真与导出环境","Prepare local simulation and export environment") class="modal-panel export-runtime-dialog">
                            <svg class="runtime-cloud" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 15a7 7 0 1 1 13-7 5 5 0 0 1 1 10M12 12v9m-4-4 4 4 4-4"/></svg>
                            <h2>{move || if installing.get(){locale.get().pick("正在准备 WonderDuck","Preparing WonderDuck")}else if paused.get(){locale.get().pick("下载已暂停","Download paused")}else{locale.get().pick("准备本机仿真与导出环境","Prepare local simulation and export environment")}}</h2>
                            {move || (!installing.get()).then(||view!{<p>{move || locale.get().pick("下载大小：1.53 GB","Download size: 1.53 GB")}</p>})}
                            <div class="runtime-location"><span>{move || locale.get().pick("环境安装位置","Environment installation location")}</span>
                                <div><span>{move || install_location.get()}</span><button type="button" class="secondary" disabled=move || installing.get() on:click=move |_| {
                                    spawn_local(async move {match api::model_choose_file(ModelFileChoice::Project).await {
                                        Ok(Some(folder))=>set_install_location.set(folder), Ok(None)=>(),Err(e)=>set_install_error.set(Some(e.coded())),
                                    }});
                                }>{folder_icon()}{move || locale.get().pick("选择位置","Choose location")}</button></div>
                            </div>
                            {move || install_error.get().map(|e| view!{<p role="alert" class="error-banner">{e}</p>})}
                            {move || if installing.get() {view!{
                                <progress max="100" value=move || percent.get().map(|v|v.to_string())></progress>
                                <p role="status">{move || percent.get().map_or_else(||locale.get().pick("正在安装运行环境…","Installing runtime…").to_owned(), |p|format!("{} {p}%",locale.get().pick("正在下载运行环境…","Downloading runtime…")))}</p>
                                {move || percent.get().is_some().then(||view!{<button type="button" class="secondary" on:click=move |_| spawn_local(async move {if let Err(e)=api::export_runtime_pause().await {set_install_error.set(Some(e.coded()));}})>{move ||locale.get().pick("暂停下载","Pause download")}</button>})}
                            }.into_any()}else{view!{
                                <button type="button" class="primary" disabled=move || install_location.get().is_empty() on:click=install_export>{move || if paused.get(){locale.get().pick("继续下载","Resume download")}else{locale.get().pick("安装并继续","Install and continue")}}</button>
                                <button type="button" class="secondary" on:click=move |_| set_prepare.set(false)>{move || locale.get().pick("返回","Back")}</button>
                            }.into_any()}}
                        </section>
                    </div>
                })}
                {move || (dialog.get()==Some(ModelDialog::Publish)).then(|| view! {
                    <div class="modal-backdrop model-backdrop"><div role="dialog" aria-modal="true" aria-label=move || copy.get().publish_title class="modal-panel model-dialog">
                        <button type="button" class="modal-close" aria-label=move || copy.get().cancel on:click=move |_| set_dialog.set(None)>"×"</button>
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
                    </form>{move || error.get().map(|message| view! { <p role="alert" class="error-banner">{message}</p> })}
                    </div></div>
                })}
            </section>
        }
}

fn folder_icon() -> impl IntoView {
    view! { <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 19V5h6l2 3h9v3M3 19l4-8h15l-4 8Z"/></svg> }
}
