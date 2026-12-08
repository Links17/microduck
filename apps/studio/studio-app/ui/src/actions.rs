//! Per-workbench simulation bindings. Model IDs survive renaming and paths
//! are resolved from the library only when a policy is requested.
use crate::{api::ModelRecord, copy::catalog, viewer::SlotText};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use studio_core::{Locale, domain::ModelSlot};

const KEY: &str = "microduck.simulation.actions.v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Binding {
    Slot(ModelSlot),
    Custom { name: String, seconds: Option<f64> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Action {
    pub model: String,
    pub binding: Binding,
}

fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .ok_or_else(|| "Simulation settings storage unavailable".into())
}

pub fn load() -> Result<Vec<Action>, String> {
    storage()?
        .get_item(KEY)
        .map_err(|_| "Cannot read simulation settings")?
        .map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
        .unwrap_or(Ok(vec![]))
}

fn assign(id: &str, binding: Option<Binding>) -> Result<(), String> {
    let mut actions = load()?;
    actions.retain(|a| {
        a.model != id
            && !matches!((&a.binding,&binding),
        (Binding::Slot(old),Some(Binding::Slot(new))) if old==new)
    });
    if let Some(binding) = binding {
        if let Binding::Custom { name, .. } = &binding
            && actions
                .iter()
                .any(|a| matches!(&a.binding, Binding::Custom{name: existing,..} if existing==name))
        {
            return Err("动作名称已被使用 / Action name already in use".into());
        }
        actions.push(Action {
            model: id.into(),
            binding,
        });
    }
    storage()?
        .set_item(
            KEY,
            &serde_json::to_string(&actions).map_err(|e| e.to_string())?,
        )
        .map_err(|_| "Cannot save simulation settings".into())
}

pub fn remove(id: &str) -> Result<(), String> {
    assign(id, None)
}

#[component]
pub fn ActionSettings(model: ModelRecord, locale: ReadSignal<Locale>) -> impl IntoView {
    let existing = load()
        .unwrap_or_default()
        .into_iter()
        .find(|a| a.model == model.id);
    let (initial_mode, initial_name, initial_seconds) = match existing.map(|a| a.binding) {
        Some(Binding::Slot(slot)) => (slot.index().to_string(), model.name.clone(), Some(2.0)),
        Some(Binding::Custom { name, seconds }) => ("custom".into(), name, seconds),
        None => ("library".into(), model.name.clone(), Some(2.0)),
    };
    let (mode, set_mode) = signal(initial_mode);
    let (name, set_name) = signal(initial_name);
    let (hold, set_hold) = signal(initial_seconds.is_none());
    let (seconds, set_seconds) = signal(initial_seconds.unwrap_or(2.0).to_string());
    let (feedback, set_feedback) = signal(String::new());
    let save = move |_| {
        let l = locale.get_untracked();
        let binding = match mode.get().as_str() {
            "library" => None,
            "custom" => {
                let name = name.get().trim().to_owned();
                if name.is_empty() {
                    set_feedback.set(l.pick("请输入动作名称", "Enter an action name").into());
                    return;
                }
                if !model
                    .contract
                    .as_ref()
                    .is_some_and(|c| c.observation == 61 && c.action == 14 && !c.recurrent)
                {
                    set_feedback.set(
                        l.pick(
                            "自定义动作需要 61 输入、14 输出的前馈 ONNX",
                            "Custom actions require a 61-input, 14-output feedforward ONNX",
                        )
                        .into(),
                    );
                    return;
                }
                let duration = if hold.get() {
                    None
                } else {
                    let Ok(s) = seconds.get().parse::<f64>() else {
                        set_feedback.set(
                            l.pick("请输入有效秒数", "Enter a duration in seconds")
                                .into(),
                        );
                        return;
                    };
                    if !(0.05..=600.0).contains(&s) {
                        set_feedback.set(
                            l.pick(
                                "时长范围为 0.05 至 600 秒",
                                "Duration must be between 0.05 and 600 seconds",
                            )
                            .into(),
                        );
                        return;
                    }
                    Some(s)
                };
                Some(Binding::Custom {
                    name,
                    seconds: duration,
                })
            }
            value => value
                .parse::<usize>()
                .ok()
                .and_then(|i| ModelSlot::ALL.get(i).copied())
                .map(Binding::Slot),
        };
        set_feedback.set(
            assign(&model.id, binding)
                .err()
                .unwrap_or_else(|| l.pick("已保存", "Saved").into()),
        );
    };
    view! {<details class="simulation-action-settings"><summary>{move || locale.get().pick("配置仿真动作","Configure simulation action")}</summary>
        <label class="field"><span>{move || locale.get().pick("导入后的用途","Use in simulation")}</span>
        <select on:change=move |e| {set_mode.set(event_target_value(&e));set_feedback.set(String::new());}>
        <option value="library" selected=move ||mode.get()=="library">{move ||locale.get().pick("仅加入模型库","Library only")}</option>
        <option value="custom" selected=move ||mode.get()=="custom">{move ||locale.get().pick("新增自定义动作","Add custom action")}</option>
        {ModelSlot::ALL.into_iter().map(|slot| view!{<option value=slot.index().to_string() selected=move ||mode.get()==slot.index().to_string()>{move ||format!("{} · {}",locale.get().pick("替换","Replace"),slot.name(&catalog(locale.get()).simulate))}</option>}).collect_view()}
        </select></label>
        {move ||(mode.get()=="custom").then(||view!{
            <label class="field">{move ||locale.get().pick("动作名称","Action name")}<input maxlength="80" prop:value=move ||name.get() on:input=move |e|set_name.set(event_target_value(&e))/></label>
            <label class="field">{move ||locale.get().pick("触发方式","Trigger mode")}<select on:change=move |e|set_hold.set(event_target_value(&e)=="hold")>
            <option value="once" selected=move ||!hold.get()>{move ||locale.get().pick("单次执行","Run once")}</option>
            <option value="hold" selected=move ||hold.get()>{move ||locale.get().pick("持续到手动退出","Hold until stopped")}</option></select></label>
            {move ||(!hold.get()).then(||view!{<label class="field">{move ||locale.get().pick("持续秒数","Duration in seconds")}<input type="number" min="0.05" max="600" step="any" prop:value=move ||seconds.get() on:input=move |e|set_seconds.set(event_target_value(&e))/></label>})}
        })}
        <button class="secondary" type="button" on:click=save>{move ||locale.get().pick("保存动作配置","Save action settings")}</button>
        <span role="status">{move ||feedback.get()}</span>
    </details>}
}
