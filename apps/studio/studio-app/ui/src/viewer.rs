//! The policy simulation console.
//!
//! Two preparation modes share one viewer: ONNX inference binds the robot's six
//! policy slots, while checkpoint simulation selects one checkpoint from the
//! local library. A start resolves the chosen models and hands them to the
//! offscreen viewer; frames return as `sim-frame` events and the screen becomes
//! the live viewport with its key-driven control bar and log.

use std::cell::Cell;
use std::rc::Rc;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use studio_core::Locale;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::api::{
    self, CameraInput, FramePayload, ModelKind, ModelRecord, ResolvedModel, ViewerFacts,
    ViewerInput, ViewerRequest, ViewerSlot, ViewerSlots, ViewerStatus,
};
use crate::copy::{SimulateText, catalog};
use crate::panel::Panel;

use studio_core::domain::ModelSlot as Slot;

pub(crate) trait SlotText {
    fn name(self, text: &SimulateText) -> &'static str;
    fn hint(self, text: &SimulateText) -> &'static str;
}

impl SlotText for Slot {
    fn name(self, text: &SimulateText) -> &'static str {
        match self {
            Self::Walking => text.slot_walking,
            Self::Standing => text.slot_standing,
            Self::SitStand => text.slot_sitstand,
            Self::GroundPick => text.slot_ground_pick,
            Self::KickLeft => text.slot_kick_left,
            Self::KickRight => text.slot_kick_right,
        }
    }

    fn hint(self, text: &SimulateText) -> &'static str {
        match self {
            Self::Walking => text.slot_walking_hint,
            Self::Standing => text.slot_standing_hint,
            Self::SitStand => text.slot_sitstand_hint,
            Self::GroundPick => text.slot_ground_pick_hint,
            Self::KickLeft => text.slot_kick_left_hint,
            Self::KickRight => text.slot_kick_right_hint,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Onnx,
    Checkpoint,
}

#[derive(Clone, Debug)]
struct Record {
    project: String,
    pid: u32,
    time: String,
    exit: i32,
}

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn number(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

pub(crate) fn candidates(models: &[ModelRecord], slot: Slot) -> Vec<ModelRecord> {
    models
        .iter()
        .filter(|model| {
            model.kind == ModelKind::Onnx
                && model.slot.map_or_else(
                    || model.task.as_deref().is_some_and(|task| slot.matches(task)),
                    |assigned| assigned == slot,
                )
        })
        .cloned()
        .collect()
}

pub(crate) fn glyph(path: &'static str) -> impl IntoView {
    view! {
        <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d=path />
        </svg>
    }
}

fn slot_art(slot: Slot) -> impl IntoView {
    let index = slot.index();
    let body = format!("slot-body-{index}");
    let head = format!("slot-head-{index}");
    match slot {
        Slot::Walking => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="62" cy="104" rx="27" ry="5" fill="#8E9195" opacity=".42" />
                <path d="M31 74l-10-2M33 80l-11 2" stroke="#FF8A2A" stroke-width="3" stroke-linecap="round" />
                <g transform="rotate(-5 60 70)">
                    <rect x="38" y="58" width="36" height="27" rx="10" fill=format!("url(#{})", body) />
                    <rect x="43" y="70" width="26" height="14" rx="7" fill="#2B2D33" />
                    <circle cx="49" cy="77" r="4.2" fill="#17181C" />
                    <circle cx="66" cy="77" r="4.2" fill="#17181C" />
                    <rect x="53" y="49" width="14" height="12" rx="4" fill="#23252B" />
                    <rect x="39" y="15" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                    <rect x="47" y="22" width="26" height="20" rx="6" fill="#15161A" />
                    <circle cx="60" cy="32" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                    <circle cx="59" cy="30" r="1.7" fill="#B9BEC7" />
                    <rect x="56" y="9" width="8" height="7" rx="3" fill="#2B2D33" />
                </g>
                <g transform="rotate(18 46 86)">
                    <rect x="42" y="78" width="9" height="22" rx="4.5" fill="#E9A700" />
                    <circle cx="46" cy="80" r="6" fill="#3E4046" />
                    <rect x="35" y="97" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <g transform="rotate(-24 74 88)">
                    <rect x="69" y="78" width="9" height="22" rx="4.5" fill="#E9A700" />
                    <circle cx="73" cy="80" r="6" fill="#3E4046" />
                    <rect x="65" y="97" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <path d="M28 92c-7-5-11-10-13-16" stroke="#45E36B" stroke-width="4" stroke-linecap="round" fill="none" />
                <path d="M15 76l-3 4 5 3" stroke="#45E36B" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" fill="none" />
            </svg>
        }.into_any(),
        Slot::Standing => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="60" cy="105" rx="24" ry="4.5" fill="#8E9195" opacity=".42" />
                <rect x="45" y="80" width="10" height="21" rx="5" fill="#E9A700" />
                <rect x="65" y="80" width="10" height="21" rx="5" fill="#E9A700" />
                <circle cx="50" cy="82" r="6" fill="#3E4046" />
                <circle cx="70" cy="82" r="6" fill="#3E4046" />
                <rect x="40" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                <rect x="62" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                <rect x="43" y="58" width="34" height="26" rx="10" fill=format!("url(#{})", body) />
                <rect x="47" y="70" width="26" height="14" rx="7" fill="#2B2D33" />
                <circle cx="53" cy="77" r="4.2" fill="#17181C" />
                <circle cx="68" cy="77" r="4.2" fill="#17181C" />
                <rect x="53" y="49" width="14" height="12" rx="4" fill="#23252B" />
                <rect x="39" y="15" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                <rect x="47" y="22" width="26" height="20" rx="6" fill="#15161A" />
                <circle cx="60" cy="32" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                <circle cx="59" cy="30" r="1.7" fill="#B9BEC7" />
                <rect x="56" y="9" width="8" height="7" rx="3" fill="#2B2D33" />
                <path d="M27 64h-6M28 71l-7 1M93 64h6M92 71l7 1" stroke="#45E36B" stroke-width="3.4" stroke-linecap="round" />
            </svg>
        }.into_any(),
        Slot::SitStand => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="60" cy="103" rx="29" ry="5" fill="#8E9195" opacity=".42" />
                <path d="M35 68l-8-1M36 75l-9 2" stroke="#FF8A2A" stroke-width="3" stroke-linecap="round" />
                <rect x="38" y="62" width="38" height="26" rx="10" fill=format!("url(#{})", body) />
                <rect x="44" y="73" width="26" height="14" rx="7" fill="#2B2D33" />
                <circle cx="50" cy="80" r="4.2" fill="#17181C" />
                <circle cx="67" cy="80" r="4.2" fill="#17181C" />
                <rect x="53" y="53" width="14" height="12" rx="4" fill="#23252B" />
                <rect x="38" y="19" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                <rect x="46" y="26" width="26" height="20" rx="6" fill="#15161A" />
                <circle cx="59" cy="36" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                <circle cx="58" cy="34" r="1.7" fill="#B9BEC7" />
                <rect x="55" y="13" width="8" height="7" rx="3" fill="#2B2D33" />
                <g transform="rotate(26 52 92)">
                    <rect x="37" y="84" width="10" height="20" rx="5" fill="#E9A700" />
                    <rect x="30" y="95" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <g transform="rotate(-26 70 92)">
                    <rect x="70" y="84" width="10" height="20" rx="5" fill="#E9A700" />
                    <rect x="69" y="95" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <path d="M88 88c6-7 8-14 7-21" stroke="#45E36B" stroke-width="4" stroke-linecap="round" fill="none" />
                <path d="M91 64l4 4 4-5" stroke="#45E36B" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" fill="none" />
            </svg>
        }.into_any(),
        Slot::GroundPick => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="64" cy="105" rx="27" ry="4.5" fill="#8E9195" opacity=".42" />
                <path d="M30 60l-7-3M31 67l-8 1" stroke="#FF8A2A" stroke-width="3" stroke-linecap="round" />
                <g transform="rotate(32 58 76)">
                    <rect x="42" y="58" width="34" height="27" rx="10" fill=format!("url(#{})", body) />
                    <rect x="47" y="70" width="25" height="14" rx="7" fill="#2B2D33" />
                    <rect x="53" y="49" width="14" height="12" rx="4" fill="#23252B" />
                </g>
                <g transform="rotate(58 48 48)">
                    <rect x="28" y="24" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                    <rect x="36" y="31" width="26" height="20" rx="6" fill="#15161A" />
                    <circle cx="49" cy="41" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                    <circle cx="48" cy="39" r="1.7" fill="#B9BEC7" />
                    <rect x="45" y="18" width="8" height="7" rx="3" fill="#2B2D33" />
                </g>
                <g transform="rotate(10 76 90)">
                    <rect x="70" y="80" width="10" height="20" rx="5" fill="#E9A700" />
                    <rect x="66" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <rect x="62" y="86" width="20" height="16" rx="3" fill="#FF9A2E" stroke="#D97A16" stroke-width="2" />
                <path d="M62 92h20" stroke="#D97A16" stroke-width="2" />
                <path d="M44 88c-4 4-7 8-8 13" stroke="#45E36B" stroke-width="3.4" stroke-linecap="round" fill="none" />
            </svg>
        }.into_any(),
        Slot::KickLeft => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="64" cy="106" rx="25" ry="4.5" fill="#8E9195" opacity=".42" />
                <path d="M32 60l-7-2M33 67l-8 1" stroke="#FF8A2A" stroke-width="3" stroke-linecap="round" />
                <rect x="44" y="56" width="34" height="27" rx="10" fill=format!("url(#{})", body) transform="rotate(-7 61 70)" />
                <rect x="48" y="69" width="26" height="14" rx="7" fill="#2B2D33" />
                <circle cx="54" cy="76" r="4.2" fill="#17181C" />
                <circle cx="70" cy="76" r="4.2" fill="#17181C" />
                <rect x="54" y="47" width="14" height="12" rx="4" fill="#23252B" />
                <rect x="40" y="13" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                <rect x="48" y="20" width="26" height="20" rx="6" fill="#15161A" />
                <circle cx="61" cy="30" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                <circle cx="60" cy="28" r="1.7" fill="#B9BEC7" />
                <rect x="57" y="7" width="8" height="7" rx="3" fill="#2B2D33" />
                <rect x="70" y="80" width="10" height="20" rx="5" fill="#E9A700" />
                <rect x="66" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                <g transform="rotate(26 48 88)">
                    <rect x="36" y="80" width="10" height="22" rx="5" fill="#E9A700" />
                    <circle cx="41" cy="82" r="6" fill="#3E4046" />
                    <rect x="30" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <circle cx="24" cy="82" r="11" fill="#F5F5F5" stroke="#1D1D1F" stroke-width="1.4" />
                <path d="M17 78l7 2 3 6 5-2M24 82l-1 7" stroke="#1D1D1F" stroke-width="1.4" fill="none" />
                <path d="M39 98c-6-2-10-5-13-9" stroke="#45E36B" stroke-width="3.6" stroke-linecap="round" fill="none" />
            </svg>
        }.into_any(),
        Slot::KickRight => view! {
            <svg viewBox="0 0 120 120" aria-hidden="true">
                <defs>
                    <linearGradient id=body.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFC21A" />
                        <stop offset="1" stop-color="#E9A700" />
                    </linearGradient>
                    <linearGradient id=head.clone() x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0" stop-color="#FFCB2C" />
                        <stop offset="1" stop-color="#EDAB00" />
                    </linearGradient>
                </defs>
                <ellipse cx="56" cy="106" rx="25" ry="4.5" fill="#8E9195" opacity=".42" />
                <path d="M88 60l7-2M87 67l8 1" stroke="#FF8A2A" stroke-width="3" stroke-linecap="round" />
                <rect x="42" y="56" width="34" height="27" rx="10" fill=format!("url(#{})", body) transform="rotate(7 59 70)" />
                <rect x="46" y="69" width="26" height="14" rx="7" fill="#2B2D33" />
                <circle cx="50" cy="76" r="4.2" fill="#17181C" />
                <circle cx="66" cy="76" r="4.2" fill="#17181C" />
                <rect x="52" y="47" width="14" height="12" rx="4" fill="#23252B" />
                <rect x="38" y="13" width="42" height="40" rx="13" fill=format!("url(#{})", head) />
                <rect x="46" y="20" width="26" height="20" rx="6" fill="#15161A" />
                <circle cx="59" cy="30" r="6" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                <circle cx="58" cy="28" r="1.7" fill="#B9BEC7" />
                <rect x="55" y="7" width="8" height="7" rx="3" fill="#2B2D33" />
                <rect x="40" y="80" width="10" height="20" rx="5" fill="#E9A700" />
                <rect x="36" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                <g transform="rotate(-26 72 88)">
                    <rect x="74" y="80" width="10" height="22" rx="5" fill="#E9A700" />
                    <circle cx="79" cy="82" r="6" fill="#3E4046" />
                    <rect x="72" y="98" width="18" height="7" rx="3.5" fill="#F7A21E" />
                </g>
                <circle cx="96" cy="82" r="11" fill="#F5F5F5" stroke="#1D1D1F" stroke-width="1.4" />
                <path d="M89 78l7 2 3 6 5-2M96 82l-1 7" stroke="#1D1D1F" stroke-width="1.4" fill="none" />
                <path d="M81 98c6-2 10-5 13-9" stroke="#45E36B" stroke-width="3.6" stroke-linecap="round" fill="none" />
            </svg>
        }.into_any(),
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Velocities {
    x: Option<f64>,
    y: Option<f64>,
    yaw: Option<f64>,
}

#[derive(Clone, Debug, Default)]
struct LaunchOptions {
    rl_root: String,
    scene: Option<String>,
    save_csv: Option<String>,
    colorway: Option<String>,
    vel: Velocities,
}

fn build_request(slots: ViewerSlots, options: LaunchOptions) -> ViewerRequest {
    ViewerRequest {
        rl_root: options.rl_root,
        slots,
        scene: options.scene,
        save_csv: options.save_csv,
        record_seconds: None,
        colorway: options.colorway,
        lin_vel_x: options.vel.x,
        lin_vel_y: options.vel.y,
        ang_vel_z: options.vel.yaw,
        new_cmd_obs: true,
        no_bam: false,
        python: None,
    }
}

async fn resolve(ids: Vec<String>) -> std::result::Result<Vec<ResolvedModel>, String> {
    api::models_resolve(ids)
        .await
        .map_err(|failure| failure.coded())
}

fn official_slots(official: &[Option<String>]) -> ViewerSlots {
    let mut slots = ViewerSlots::default();
    for (index, path) in official.iter().enumerate() {
        if let Some(path) = path {
            slots.set(
                index,
                ViewerSlot {
                    path: path.clone(),
                    task: None,
                },
            );
        }
    }
    slots
}

fn has_base(onnx: &[Option<String>], official: &[Option<String>]) -> bool {
    (0..3).any(|index| onnx[index].is_some() || official[index].is_some())
}

async fn prepare_request(
    picked: Vec<(usize, String)>,
    official: Vec<Option<String>>,
    options: LaunchOptions,
) -> std::result::Result<ViewerRequest, String> {
    let ids = picked.iter().map(|(_, id)| id.clone()).collect();
    let resolved = resolve(ids).await?;
    let mut slots = official_slots(&official);
    for ((index, _), model) in picked.iter().zip(resolved) {
        slots.set(*index, slot_of(model));
    }
    Ok(build_request(slots, options))
}

async fn prepare_checkpoint(
    id: String,
    options: LaunchOptions,
    task: Option<String>,
) -> std::result::Result<ViewerRequest, String> {
    let Some(mut model) = resolve(vec![id]).await?.into_iter().next() else {
        return Err("the model library returned no record".to_owned());
    };
    let mut slots = ViewerSlots::default();
    model.task = model.task.or(task);
    slots.set(index_for_task(model.task.as_deref()), slot_of(model));
    Ok(build_request(slots, options))
}

fn index_for_task(task: Option<&str>) -> usize {
    task.and_then(|task| {
        Slot::ALL
            .into_iter()
            .find(|slot| slot.matches(task))
            .map(Slot::index)
    })
    .unwrap_or(0)
}

fn slot_of(model: ResolvedModel) -> ViewerSlot {
    ViewerSlot {
        path: model.path,
        task: if model.kind == ModelKind::Checkpoint {
            model.task
        } else {
            None
        },
    }
}

#[component]
pub fn SimViewer(locale: ReadSignal<Locale>, set_panel: WriteSignal<Panel>) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).simulate);
    let (mode, set_mode) = signal(Mode::Onnx);
    let (models, set_models) = signal(Vec::<ModelRecord>::new());
    let (onnx, set_onnx) = signal(vec![Option::<String>::None; 6]);
    let (official, set_official) = signal(vec![Option::<String>::None; 6]);
    let (checkpoint, set_checkpoint) = signal(Option::<String>::None);
    let bindings = crate::actions::load();
    let (custom, set_custom) = signal(Vec::<(String, String, Option<f64>)>::new());
    let initial = crate::panel::take_model();
    let assigned = initial
        .as_ref()
        .and_then(|m| bindings.as_ref().ok()?.iter().find(|a| a.model == m.id))
        .map(|a| a.binding.clone());
    let initial_task = StoredValue::new(
        initial
            .as_ref()
            .and_then(|m| m.task.clone().map(|task| (m.id.clone(), task))),
    );
    let auto_start = initial.as_ref().is_some_and(|m| m.kind == ModelKind::Onnx);
    let standalone = assigned.is_none()
        && initial
            .as_ref()
            .is_some_and(|m| m.kind == ModelKind::Onnx && m.slot.is_none() && m.task.is_none());
    if let Some(model) = initial {
        match model.kind {
            ModelKind::Checkpoint => {
                set_mode.set(Mode::Checkpoint);
                set_checkpoint.set(Some(model.id));
            }
            ModelKind::Onnx if matches!(assigned, Some(crate::actions::Binding::Custom { .. })) => {
            }
            ModelKind::Onnx => {
                let index = match assigned {
                    Some(crate::actions::Binding::Slot(slot)) => Some(slot),
                    _ => model.slot,
                }
                .map(Slot::index)
                .unwrap_or_else(|| index_for_task(model.task.as_deref()));
                set_onnx.update(|slots| slots[index] = Some(model.id));
            }
        }
    }
    let (menu, set_menu) = signal(Option::<usize>::None);
    let (checkpoint_menu, set_checkpoint_menu) = signal(false);
    let (advanced, set_advanced) = signal(false);
    let (scene_open, set_scene_open) = signal(false);
    let (speed_open, set_speed_open) = signal(false);
    let (record_open, set_record_open) = signal(false);
    let (rl_root, set_rl_root) = signal(String::new());
    let (scene, set_scene) = signal(String::new());
    let (colorway, set_colorway) = signal("yellow".to_owned());
    let (vel_x, set_vel_x) = signal("0".to_owned());
    let (vel_y, set_vel_y) = signal("0".to_owned());
    let (vel_yaw, set_vel_yaw) = signal("0".to_owned());
    let (save_csv, set_save_csv) = signal(false);
    let (force, set_force) = signal("8".to_owned());
    let (height, set_height) = signal("15".to_owned());
    let (direction, set_direction) = signal("180".to_owned());
    let (duration, set_duration) = signal("100".to_owned());
    let (facts, set_facts) = signal(Option::<ViewerFacts>::None);
    let (status, set_status) = signal(Option::<ViewerStatus>::None);
    let (frame, set_frame) = signal(Option::<FramePayload>::None);
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let (toast, set_toast) = signal(Option::<String>::None);
    let (paused, set_paused) = signal(false);
    let (speed, set_speed) = signal(1.0_f64);
    let (ending, set_ending) = signal(false);
    let (done, set_done) = signal(false);
    let (frozen, set_frozen) = signal(Vec::<String>::new());
    let (last_record, set_last_record) = signal(Option::<Record>::None);
    let (fps, set_fps) = signal(0.0_f64);
    let (follow, set_follow) = signal(true);
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let run_root = NodeRef::<leptos::html::Div>::new();
    let log_node = NodeRef::<leptos::html::Div>::new();
    let decoding = Rc::new(Cell::new(false));
    let frame_count = Rc::new(Cell::new(0_u32));

    let official_count =
        Memo::new(move |_| onnx.get().iter().filter(|slot| slot.is_none()).count());
    let local_count = Memo::new(move |_| onnx.get().iter().filter(|slot| slot.is_some()).count());

    {
        let poll = set_interval(
            move || {
                spawn_local(async move {
                    if facts.get_untracked().is_some() {
                        match api::viewer_status().await {
                            Ok(state) => {
                                let running = state.running;
                                let logs = state.logs.clone();
                                let failure = state.error.clone();
                                set_status.set(Some(state));
                                if !running
                                    && !ending.get_untracked()
                                    && facts.get_untracked().is_some()
                                {
                                    set_frozen.set(logs);
                                    set_facts.set(None);
                                    set_frame.set(None);
                                    if let Some(message) = failure {
                                        set_error.set(Some(message));
                                    }
                                    set_done.set(true);
                                }
                            }
                            Err(failure) => set_error.set(Some(failure.coded())),
                        }
                    }
                });
            },
            std::time::Duration::from_millis(500),
        );
        on_cleanup(move || {
            if let Ok(handle) = &poll {
                handle.clear();
            }
        });
    }

    {
        let counter = Rc::clone(&frame_count);
        let poll = set_interval(
            move || {
                let count = counter.replace(0);
                set_fps.set(count as f64);
            },
            std::time::Duration::from_secs(1),
        );
        on_cleanup(move || {
            if let Ok(handle) = &poll {
                handle.clear();
            }
        });
    }

    {
        let frame_count = Rc::clone(&frame_count);
        spawn_local(async move {
            let _ = api::listen_frames(move |payload| {
                frame_count.set(frame_count.get() + 1);
                set_frame.set(Some(payload));
            })
            .await;
        });
    }

    {
        let decoding = Rc::clone(&decoding);
        Effect::new(move |_| {
            let Some(payload) = frame.get() else {
                return;
            };
            let Some(canvas) = canvas.get() else {
                return;
            };
            if decoding.replace(true) {
                return;
            }
            let decoding = Rc::clone(&decoding);
            spawn_local(async move {
                if let Some(context) = context(&canvas) {
                    if canvas.width() != payload.width || canvas.height() != payload.height {
                        canvas.set_width(payload.width);
                        canvas.set_height(payload.height);
                    }
                    match decode(&payload).await {
                        Ok(bitmap) => {
                            let _ = context.draw_image_with_image_bitmap(&bitmap, 0.0, 0.0);
                        }
                        Err(message) => set_error.set(Some(format!("frame decode: {message}"))),
                    }
                }
                decoding.set(false);
            });
        });
    }

    Effect::new(move |_| {
        if facts.get().is_some()
            && let Some(root) = run_root.get()
        {
            let _ = root.focus();
        }
    });

    Effect::new(move |_| {
        let _ = status.get();
        if follow.get()
            && let Some(node) = log_node.get()
        {
            node.set_scroll_top(node.scroll_height());
        }
    });

    let send = move |command: &'static str, args: Vec<Value>| {
        if facts.get_untracked().is_none() {
            return;
        }
        spawn_local(async move {
            let input = ViewerInput {
                command: command.to_owned(),
                args,
            };
            match api::viewer_input(input).await {
                Ok(()) => set_error.set(None),
                Err(failure) => set_error.set(Some(failure.coded())),
            }
        });
    };

    let drive = move |forward: f64, turn: f64, lateral: f64| {
        send("drive", vec![json(forward), json(turn), json(lateral)]);
    };
    let toggle_pause = move || {
        set_paused.update(|paused| *paused = !*paused);
        send("key", vec![Value::String("t".to_owned())]);
    };
    let reset_scene = move || send("reset", vec![]);
    let apply_push = move || {
        let force = number(&force.get_untracked()).unwrap_or(8.0);
        let height = number(&height.get_untracked()).unwrap_or(15.0);
        let direction = number(&direction.get_untracked()).unwrap_or(180.0);
        let duration = number(&duration.get_untracked()).unwrap_or(100.0);
        send(
            "push",
            vec![json(force), json(height), json(direction), json(duration)],
        );
    };

    let restore = move |_| set_onnx.set(vec![None; 6]);
    let choose = move |index: usize, value: Option<String>| {
        set_onnx.update(|slots| slots[index] = value);
        set_menu.set(None);
    };

    let start = move |standalone: bool| {
        if busy.get() {
            return;
        }
        let text = catalog(locale.get_untracked()).simulate;
        set_error.set(None);
        set_toast.set(None);
        let checkpoint_id = if mode.get_untracked() == Mode::Checkpoint {
            match checkpoint.get_untracked() {
                Some(id) => Some(id),
                None => {
                    set_error.set(Some(text.select_checkpoint.to_owned()));
                    return;
                }
            }
        } else {
            None
        };
        let onnx = onnx.get_untracked();
        let picked: Vec<(usize, String)> = onnx
            .iter()
            .enumerate()
            .filter_map(|(index, id)| id.clone().map(|id| (index, id)))
            .collect();
        let official = if standalone {
            vec![None; Slot::ALL.len()]
        } else {
            official.get_untracked()
        };
        if checkpoint_id.is_none() && !has_base(&onnx, &official) {
            set_error.set(Some(text.start_needs_base.to_owned()));
            return;
        }
        let root = rl_root.get_untracked();
        if root.trim().is_empty() {
            set_error.set(Some(text.project_required.to_owned()));
            return;
        }
        let options = LaunchOptions {
            rl_root: root.clone(),
            scene: blank(scene.get_untracked()),
            save_csv: save_csv.get_untracked().then(|| "auto".to_owned()),
            colorway: blank(colorway.get_untracked()),
            vel: Velocities {
                x: number(&vel_x.get_untracked()),
                y: number(&vel_y.get_untracked()),
                yaw: number(&vel_yaw.get_untracked()),
            },
        };
        set_busy.set(true);
        set_ending.set(false);
        set_done.set(false);
        set_frozen.set(Vec::new());
        set_frame.set(None);
        set_paused.set(false);
        set_error.set(None);
        spawn_local(async move {
            let prepared = match checkpoint_id {
                Some(id) => {
                    let task = initial_task
                        .get_value()
                        .filter(|(key, _)| key == &id)
                        .map(|(_, task)| task);
                    prepare_checkpoint(id, options, task).await
                }
                None => prepare_request(picked, official, options).await,
            };
            match prepared {
                Ok(request) => match api::viewer_start(request).await {
                    Ok(started) => {
                        set_last_record.set(Some(Record {
                            project: root,
                            pid: started.pid,
                            time: js_sys::Date::new_0().to_iso_string().into(),
                            exit: 0,
                        }));
                        set_facts.set(Some(started));
                        match api::viewer_status().await {
                            Ok(state) => set_status.set(Some(state)),
                            Err(failure) => set_error.set(Some(failure.coded())),
                        }
                    }
                    Err(failure) => set_error.set(Some(failure.coded())),
                },
                Err(message) => set_error.set(Some(message)),
            }
            set_busy.set(false);
        });
    };

    spawn_local(async move {
        match (bindings, api::models_list(None).await) {
            (Ok(bindings), Ok(list)) => {
                let mut custom = Vec::new();
                for a in bindings {
                    if !list.iter().any(|m| m.id == a.model) {
                        continue;
                    }
                    match a.binding {
                        crate::actions::Binding::Slot(slot) => {
                            if !standalone {
                                set_onnx.update(|slots| {
                                    slots[slot.index()].get_or_insert(a.model);
                                });
                            }
                        }
                        crate::actions::Binding::Custom { name, seconds } => {
                            custom.push((a.model, name, seconds))
                        }
                    }
                }
                set_models.set(list);
                set_custom.set(custom);
            }
            (Err(message), _) => {
                set_error.set(Some(message));
                return;
            }
            (_, Err(failure)) => {
                set_error.set(Some(failure.coded()));
                return;
            }
        }
        let found = match api::viewer_defaults().await {
            Ok(found) => found,
            Err(failure) => {
                set_error.set(Some(failure.coded()));
                return;
            }
        };
        if let Some(project) = found.project {
            set_rl_root.update(|root| {
                if root.trim().is_empty() {
                    *root = project;
                }
            });
        }
        if let Some(default_scene) = found.scene {
            set_scene.update(|value| {
                if value.trim().is_empty() {
                    *value = default_scene;
                }
            });
        }
        set_official.set(found.models);
        if auto_start {
            start(standalone);
        }
    });

    let end = move |_| {
        if ending.get() || busy.get() {
            return;
        }
        set_ending.set(true);
        let mut logs = status
            .get_untracked()
            .map(|state| state.logs)
            .unwrap_or_default();
        if !logs.iter().any(|line| line.contains("Quit requested")) {
            logs.push("Quit requested".to_owned());
        }
        if !logs.iter().any(|line| line.contains("Inference stopped")) {
            logs.push("Inference stopped.".to_owned());
        }
        set_frozen.set(logs);
        spawn_local(async move {
            let _ = api::viewer_stop().await;
            set_facts.set(None);
            set_status.set(None);
            set_frame.set(None);
            set_paused.set(false);
            set_ending.set(false);
            set_done.set(true);
        });
    };

    let back = move |_| {
        set_done.set(false);
        set_frozen.set(Vec::new());
        set_status.set(None);
        set_error.set(None);
        set_toast.set(None);
    };

    let copy_command = move |_| {
        let text = catalog(locale.get_untracked()).simulate;
        let checkpoint_id = if mode.get_untracked() == Mode::Checkpoint {
            let Some(id) = checkpoint.get_untracked() else {
                set_toast.set(Some(text.select_checkpoint.to_owned()));
                return;
            };
            Some(id)
        } else {
            None
        };
        let onnx = onnx.get_untracked();
        let picked: Vec<(usize, String)> = onnx
            .iter()
            .enumerate()
            .filter_map(|(index, id)| id.clone().map(|id| (index, id)))
            .collect();
        let official = official.get_untracked();
        if checkpoint_id.is_none() && !has_base(&onnx, &official) {
            set_toast.set(Some(text.start_needs_base.to_owned()));
            return;
        }
        let root = rl_root.get_untracked();
        if root.trim().is_empty() {
            set_toast.set(Some(text.project_required.to_owned()));
            return;
        }
        let options = LaunchOptions {
            rl_root: root,
            scene: blank(scene.get_untracked()),
            save_csv: save_csv.get_untracked().then(|| "auto".to_owned()),
            colorway: blank(colorway.get_untracked()),
            vel: Velocities {
                x: number(&vel_x.get_untracked()),
                y: number(&vel_y.get_untracked()),
                yaw: number(&vel_yaw.get_untracked()),
            },
        };
        spawn_local(async move {
            let prepared = match checkpoint_id {
                Some(id) => {
                    let task = initial_task
                        .get_value()
                        .filter(|(key, _)| key == &id)
                        .map(|(_, task)| task);
                    prepare_checkpoint(id, options, task).await
                }
                None => prepare_request(picked, official, options).await,
            };
            match prepared {
                Ok(request) => match api::viewer_preview(request).await {
                    Ok(command) => {
                        if let Some(window) = web_sys::window() {
                            let clipboard = window.navigator().clipboard();
                            let _ = JsFuture::from(clipboard.write_text(&command)).await;
                            set_toast.set(Some(text.copy_command_toast.to_owned()));
                            let handle = leptos::leptos_dom::helpers::set_timeout(
                                move || set_toast.set(None),
                                std::time::Duration::from_secs(5),
                            );
                            let _ = handle;
                        }
                    }
                    Err(failure) => set_toast.set(Some(failure.coded())),
                },
                Err(message) => set_toast.set(Some(message)),
            }
        });
    };

    let (drag, set_drag) = signal(Option::<(i32, i32, i32)>::None);
    let drag_move = move |event: web_sys::PointerEvent| {
        if let Some((button, x, y)) = drag.get() {
            let dx = event.client_x() - x;
            let dy = event.client_y() - y;
            if dx == 0 && dy == 0 {
                return;
            }
            set_drag.set(Some((button, event.client_x(), event.client_y())));
            let camera = if button == 2 {
                CameraInput {
                    pan_x: dx as f64 / 240.0,
                    pan_y: dy as f64 / 240.0,
                    ..CameraInput::default()
                }
            } else {
                CameraInput {
                    orbit_x: dx as f64 / 320.0,
                    orbit_y: dy as f64 / 320.0,
                    ..CameraInput::default()
                }
            };
            spawn_local(async move {
                let _ = api::viewer_camera(camera).await;
            });
        }
    };
    let wheel = move |event: web_sys::WheelEvent| {
        event.prevent_default();
        let zoom = -event.delta_y() * 0.002;
        spawn_local(async move {
            let _ = api::viewer_camera(CameraInput {
                zoom,
                ..CameraInput::default()
            })
            .await;
        });
    };
    let reset_camera = move |_| {
        spawn_local(async move {
            let _ = api::viewer_camera(CameraInput {
                reset: true,
                ..CameraInput::default()
            })
            .await;
        });
    };

    let typing = |event: &web_sys::KeyboardEvent| {
        event
            .target()
            .and_then(|target| target.dyn_into::<web_sys::HtmlElement>().ok())
            .is_some_and(|element| {
                matches!(element.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
            })
    };
    let key_down = move |event: web_sys::KeyboardEvent| {
        if event.repeat() || facts.get_untracked().is_none() || typing(&event) {
            return;
        }
        match event.key().as_str() {
            "w" | "W" => drive(1.0, 0.0, 0.0),
            "s" | "S" => drive(-1.0, 0.0, 0.0),
            "a" | "A" => {
                if event.shift_key() {
                    drive(0.0, 0.0, 1.0);
                } else {
                    drive(0.0, 1.0, 0.0);
                }
            }
            "d" | "D" => {
                if event.shift_key() {
                    drive(0.0, 0.0, -1.0);
                } else {
                    drive(0.0, -1.0, 0.0);
                }
            }
            "x" | "X" => drive(0.0, 0.0, 0.0),
            "g" | "G" => send("key", vec![Value::String("g".to_owned())]),
            "r" | "R" => send("key", vec![Value::String("y".to_owned())]),
            "q" | "Q" => send("key", vec![Value::String("k".to_owned())]),
            "e" | "E" => send("key", vec![Value::String("l".to_owned())]),
            " " => reset_scene(),
            "t" | "T" => toggle_pause(),
            "p" | "P" => apply_push(),
            _ => return,
        }
        event.prevent_default();
    };
    let key_up = move |event: web_sys::KeyboardEvent| {
        if facts.get_untracked().is_none() || typing(&event) {
            return;
        }
        match event.key().as_str() {
            "w" | "W" | "s" | "S" | "a" | "A" | "d" | "D" | "x" | "X" => {
                drive(0.0, 0.0, 0.0);
            }
            _ => return,
        }
        event.prevent_default();
    };

    let key_down_handle =
        leptos::leptos_dom::helpers::window_event_listener(leptos::ev::keydown, key_down);
    let key_up_handle =
        leptos::leptos_dom::helpers::window_event_listener(leptos::ev::keyup, key_up);
    on_cleanup(move || {
        key_down_handle.remove();
        key_up_handle.remove();
    });

    let logs = Memo::new(move |_| {
        if done.get() {
            frozen.get()
        } else {
            status.get().map(|state| state.logs).unwrap_or_default()
        }
    });

    let walking_name = Memo::new(move |_| {
        onnx.get()
            .first()
            .and_then(|id| id.as_ref())
            .and_then(|id| {
                models
                    .get()
                    .into_iter()
                    .find(|model| &model.id == id)
                    .map(|model| model.name)
            })
            .unwrap_or_else(|| "velocity.onnx".to_owned())
    });

    view! {
        <div class="sim-console">
            {move || if done.get() {
                let text = copy.get();
                view! {
                    <div class="summary-view">
                        <h1 class="sim-title">{text.run_sim}</h1>
                        <p class="summary-model">{walking_name.get()}</p>
                        <p class="summary-state">{text.ended}</p>
                        <div class="sim-log summary-log">
                            <div class="log-head">
                                <h2>{text.sim_log}</h2>
                            </div>
                            <div class="log-body">
                                {move || logs.get().join("\n")}
                            </div>
                        </div>
                        <footer class="sim-footer">
                            <span></span>
                            <button type="button" class="primary" on:click=back>
                                {glyph("M13 5l7 7-7 7M20 12H4")}
                                {text.back_to_prep}
                            </button>
                        </footer>
                    </div>
                }.into_any()
            } else if facts.get().is_some() {
                let text = copy.get();
                view! {
                    <div
                        class="run-view"
                        tabindex="0"
                        node_ref=run_root
                    >
                        <div class="viewport-card">
                            <canvas
                                node_ref=canvas
                                width="960"
                                height="540"
                                on:pointerdown=move |event: web_sys::PointerEvent| {
                                    event.prevent_default();
                                    set_drag.set(Some((event.button() as i32, event.client_x(), event.client_y())));
                                }
                                on:pointermove=drag_move
                                on:pointerup=move |_| set_drag.set(None)
                                on:pointerleave=move |_| set_drag.set(None)
                                on:contextmenu=move |event: web_sys::MouseEvent| event.prevent_default()
                                on:wheel=wheel
                                on:dblclick=reset_camera
                            ></canvas>
                            {move || frame.get().is_none().then(|| view! {
                                <p class="connecting">{text.connecting_view}</p>
                            })}
                            <span class="fps">{format!("{:.1} FPS", fps.get())}</span>
                        </div>

                        {move || error.get().map(|message| view! {
                            <p class="error-banner" role="alert">{message}</p>
                        })}

                        <div class="controls-bar">
                            <div class="ctl-group">
                                <span class="ctl-label">{text.run_move}</span>
                                <div class="ctl-row">
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(1.0, 0.0, 0.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M12 19V5M6 11l6-6 6 6")}
                                        <span class="ctl-name">{text.forward}</span>
                                        <kbd class="keycap">"W"</kbd>
                                    </button>
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(0.0, 0.0, 1.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M19 12H5M11 6l-6 6 6 6")}
                                        <span class="ctl-name">{text.left}</span>
                                        <kbd class="keycap">"Shift+A"</kbd>
                                    </button>
                                    <button type="button" class="ctl-key" on:click=move |_| drive(0.0, 0.0, 0.0)>
                                        {glyph("M6 6h12v12H6z")}
                                        <span class="ctl-name">{text.run_stop}</span>
                                        <kbd class="keycap">"X"</kbd>
                                    </button>
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(0.0, 0.0, -1.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M5 12h14M13 6l6 6-6 6")}
                                        <span class="ctl-name">{text.right}</span>
                                        <kbd class="keycap">"Shift+D"</kbd>
                                    </button>
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(-1.0, 0.0, 0.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M12 5v14M6 13l6 6 6-6")}
                                        <span class="ctl-name">{text.back}</span>
                                        <kbd class="keycap">"S"</kbd>
                                    </button>
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(0.0, 1.0, 0.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M4 12a8 8 0 1 0 3-6.2M4 4v5h5")}
                                        <span class="ctl-name">{text.turn_left}</span>
                                        <kbd class="keycap">"A"</kbd>
                                    </button>
                                    <button
                                        type="button"
                                        class="ctl-key"
                                        on:pointerdown=move |_| drive(0.0, -1.0, 0.0)
                                        on:pointerup=move |_| drive(0.0, 0.0, 0.0)
                                        on:pointerleave=move |_| drive(0.0, 0.0, 0.0)
                                    >
                                        {glyph("M20 12a8 8 0 1 1-3-6.2M20 4v5h-5")}
                                        <span class="ctl-name">{text.turn_right}</span>
                                        <kbd class="keycap">"D"</kbd>
                                    </button>
                                </div>
                            </div>

                            <div class="ctl-group">
                                <span class="ctl-label">{text.run_actions}</span>
                                <div class="ctl-row">
                                    <button type="button" class="ctl-key" on:click=move |_| send("key", vec![Value::String("g".to_owned())])>
                                        {glyph("M12 4v12M7 13l5 5 5-5M5 20h14")}
                                        <span class="ctl-name">{text.run_peck}</span>
                                        <kbd class="keycap">"G"</kbd>
                                    </button>
                                    <button type="button" class="ctl-key" on:click=move |_| send("key", vec![Value::String("y".to_owned())])>
                                        {glyph("M7 5v7a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2V5M7 9h10M9 14v3a2 2 0 0 0 2 2h2a2 2 0 0 0 2-2v-3")}
                                        <span class="ctl-name">{text.run_sit_stand}</span>
                                        <kbd class="keycap">"R"</kbd>
                                    </button>
                                    <button type="button" class="ctl-key" on:click=move |_| send("key", vec![Value::String("k".to_owned())])>
                                        {glyph("M5 4v8a3 3 0 0 0 3 3h5l4 5M8 15h6")}
                                        <span class="ctl-name">{text.run_kick_left}</span>
                                        <kbd class="keycap">"Q"</kbd>
                                    </button>
                                    <button type="button" class="ctl-key" on:click=move |_| send("key", vec![Value::String("l".to_owned())])>
                                        {glyph("M19 4v8a3 3 0 0 1-3 3h-5l-4 5M16 15H10")}
                                        <span class="ctl-name">{text.run_kick_right}</span>
                                        <kbd class="keycap">"E"</kbd>
                                    </button>
                                    <button type="button" class="ctl-key" on:click=move |_| reset_scene()>
                                        {glyph("M4 12a8 8 0 1 0 2.3-5.7M4 4v5h5")}
                                        <span class="ctl-name">{text.run_reset}</span>
                                        <kbd class="keycap">"Space"</kbd>
                                    </button>
                                </div>
                            </div>

                            <div class="ctl-group ctl-disturb">
                                <span class="ctl-label">{text.run_disturb}</span>
                                <div class="ctl-row ctl-inputs">
                                    <button type="button" class="ctl-key" on:click=move |_| apply_push()>
                                        {glyph("M4 12h9M13 12l-3-3M13 12l-3 3M18 4v16")}
                                        <span class="ctl-name">{text.apply_push}</span>
                                        <kbd class="keycap">"P"</kbd>
                                    </button>
                                    <label class="ctl-field">
                                        <span>{text.force}</span>
                                        <input
                                            type="number"
                                            prop:value=move || force.get()
                                            on:input=move |event| set_force.set(event_target_value(&event))
                                        />
                                    </label>
                                    <label class="ctl-field">
                                        <span>{text.height}</span>
                                        <input
                                            type="number"
                                            prop:value=move || height.get()
                                            on:input=move |event| set_height.set(event_target_value(&event))
                                        />
                                    </label>
                                    <label class="ctl-field">
                                        <span>{text.direction}</span>
                                        <input
                                            type="number"
                                            prop:value=move || direction.get()
                                            on:input=move |event| set_direction.set(event_target_value(&event))
                                        />
                                    </label>
                                    <label class="ctl-field">
                                        <span>{text.duration}</span>
                                        <input
                                            type="number"
                                            prop:value=move || duration.get()
                                            on:input=move |event| set_duration.set(event_target_value(&event))
                                        />
                                    </label>
                                </div>
                            </div>

                            <div class="ctl-group ctl-sim">
                                <span class="ctl-label">{text.run_sim}</span>
                                <div class="ctl-row">
                                    <div class="ctl-speed">
                                        <div class="ctl-speed-head">
                                            <span>{text.speed_multiplier}</span>
                                            <strong>{format!("{speed:.2}×", speed = speed.get())}</strong>
                                        </div>
                                        <input
                                            type="range"
                                            min="0.25"
                                            max="2"
                                            step="0.25"
                                            prop:value=move || speed.get().to_string()
                                            on:input=move |event| {
                                                let value = event_target_value(&event).parse::<f64>().unwrap_or(1.0);
                                                set_speed.set(value);
                                                send("speed", vec![json(value)]);
                                            }
                                        />
                                    </div>
                                    <button type="button" class="ctl-key" on:click=move |_| toggle_pause()>
                                        {move || if paused.get() {
                                            glyph("M8 5.5v13l10.5-6.5Z")
                                        } else {
                                            glyph("M9 5v14M15 5v14")
                                        }}
                                        <span class="ctl-name">
                                            {move || if paused.get() { text.run_resume } else { text.run_pause }}
                                        </span>
                                        <kbd class="keycap">"T"</kbd>
                                    </button>
                                </div>
                            </div>
                        </div>

                            {move ||(!custom.get().is_empty()).then(||view!{
                                <div class="custom-action-bar"><span class="ctl-label">{locale.get().pick("自定义动作","Custom actions")}</span><div class="custom-action-buttons">
                                {custom.get().into_iter().map(|(id,name,seconds)|view!{
                                    <button class="secondary" type="button" on:click=move |_|{
                                        let id=id.clone();
                                        spawn_local(async move {
                                            match api::model_path(id).await {
                                                Ok(path)=>send("action",vec![Value::String(path),json(seconds.unwrap_or(0.0))]),
                                                Err(failure)=>set_error.set(Some(failure.coded())),
                                            }
                                        });
                                    }>{name}</button>
                                }).collect_view()}
                                <button class="ghost" type="button" on:click=move |_|send("endAction",vec![])>{locale.get().pick("退出动作","Exit action")}</button>
                                </div></div>
                            })}
                        <div class="sim-log">
                            <div class="log-head">
                                <h2>{text.sim_log}</h2>
                                <label class="follow">
                                    <input
                                        type="checkbox"
                                        prop:checked=move || follow.get()
                                        on:change=move |event| set_follow.set(event_target_checked(&event))
                                    />
                                    <span>{text.follow_latest}</span>
                                </label>
                            </div>
                            <div class="log-body" node_ref=log_node>
                                {move || logs.get().join("\n")}
                            </div>
                        </div>

                        <footer class="sim-footer">
                            <span></span>
                            <button type="button" class="primary" disabled=move || ending.get() on:click=end>
                                {glyph("M14 4h5v5M19 4l-8 8M10 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-4")}
                                {text.end_simulation}
                            </button>
                        </footer>
                    </div>
                }.into_any()
            } else {
                let text = copy.get();
                view! {
                    <div class="sim-picker">
                        <header class="sim-head">
                            <h1 class="sim-title">{text.sim_title}</h1>
                            <button
                                type="button"
                                class="sim-manage"
                                on:click=move |_| set_panel.set(Panel::Models)
                            >
                                {text.manage_models}
                            </button>
                        </header>

                        <div class="segmented" role="tablist">
                            <button
                                type="button"
                                role="tab"
                                class="segment"
                                class:active=move || mode.get() == Mode::Onnx
                                aria-selected=move || (mode.get() == Mode::Onnx).to_string()
                                on:click=move |_| set_mode.set(Mode::Onnx)
                            >
                                {text.tab_onnx}
                            </button>
                            <button
                                type="button"
                                role="tab"
                                class="segment"
                                class:active=move || mode.get() == Mode::Checkpoint
                                aria-selected=move || (mode.get() == Mode::Checkpoint).to_string()
                                on:click=move |_| set_mode.set(Mode::Checkpoint)
                            >
                                {text.tab_checkpoint}
                            </button>
                        </div>

                        <div class="sim-scroll">
                            {move || if mode.get() == Mode::Onnx {
                                let text = copy.get();
                                view! {
                                    {move ||(!custom.get().is_empty()).then(||view!{
                                        <div class="custom-action-bar"><strong>{locale.get().pick("可在仿真中触发的动作","Actions available during simulation")}</strong>
                                            <span>{custom.get().into_iter().map(|(_,name,_)|name).collect::<Vec<_>>().join(" · ")}</span>
                                        </div>
                                    })}
                                    <div class="slot-grid">
                                        {Slot::ALL.into_iter().map(|slot| {
                                            let index = slot.index();
                                            view! {
                                                <article class="slot-card">
                                                    <div class="slot-top">
                                                        <div class="slot-thumb">{slot_art(slot)}</div>
                                                        <div class="slot-copy">
                                                            <span class="slot-badge">
                                                                {if slot.basic() { text.slot_basic } else { text.slot_action }}
                                                            </span>
                                                            <h3 class="slot-title">{slot.name(&text)}</h3>
                                                            <p class="slot-sub">{slot.hint(&text)}</p>
                                                        </div>
                                                    </div>
                                                    <div class="slot-field">
                                                        <button
                                                            type="button"
                                                            class="slot-select"
                                                            aria-haspopup="listbox"
                                                            aria-expanded=move || (menu.get() == Some(index)).to_string()
                                                            on:click=move |_| {
                                                                set_checkpoint_menu.set(false);
                                                                set_menu.update(|open| {
                                                                    *open = if *open == Some(index) { None } else { Some(index) };
                                                                });
                                                            }
                                                        >
                                                            <span class="slot-select-label">
                                                                {move || {
                                                                    let text = copy.get();
                                                                    match onnx.get()[index].clone() {
                                                                        None => text.official_default.to_owned(),
                                                                        Some(id) => models
                                                                            .get()
                                                                            .into_iter()
                                                                            .find(|model| model.id == id)
                                                                            .map(|model| model.name)
                                                                            .unwrap_or(id),
                                                                    }
                                                                }}
                                                            </span>
                                                            {move || onnx.get()[index].is_none().then(|| view! {
                                                                <span class="slot-pill">{text.official}</span>
                                                            })}
                                                            {glyph("M6 9l6 6 6-6")}
                                                        </button>
                                                        {move || (menu.get() == Some(index)).then(|| view! {
                                                            <div class="menu-scrim" on:click=move |_| set_menu.set(None)></div>
                                                        })}
                                                        {move || (menu.get() == Some(index)).then(|| {
                                                            let text = copy.get();
                                                            let local = candidates(&models.get(), slot);
                                                            view! {
                                                                <div class="slot-menu" role="listbox">
                                                                    <button type="button" class="slot-menu-item" on:click=move |_| choose(index, None)>
                                                                        <span class="slot-menu-check">
                                                                            {move || onnx.get()[index].is_none().then(|| glyph("M5 12l5 5L20 7"))}
                                                                        </span>
                                                                        <span>{text.official_latest}</span>
                                                                    </button>
                                                                    <p class="slot-menu-label">{text.software_library}</p>
                                                                    {if local.is_empty() {
                                                                        view! {
                                                                            <p class="slot-menu-empty">{text.no_slot_models}</p>
                                                                        }.into_any()
                                                                    } else {
                                                                        local.into_iter().map(|model| {
                                                                            let id = model.id.clone();
                                                                            let selected = move || {
                                                                                onnx.get()[index].as_deref() == Some(id.as_str())
                                                                            };
                                                                            view! {
                                                                                <button
                                                                                    type="button"
                                                                                    class="slot-menu-item"
                                                                                    on:click=move |_| choose(index, Some(model.id.clone()))
                                                                                >
                                                                                    <span class="slot-menu-check">
                                                                                        {move || selected().then(|| glyph("M5 12l5 5L20 7"))}
                                                                                    </span>
                                                                                    <span>{model.name.clone()}</span>
                                                                                </button>
                                                                            }
                                                                        }).collect_view().into_any()
                                                                    }}
                                                                    <div class="slot-menu-sep"></div>
                                                                    <button type="button" class="slot-menu-item" on:click=move |_| choose(index, None)>
                                                                        <span class="slot-menu-check"></span>
                                                                        <span>{text.restore_official}</span>
                                                                    </button>
                                                                </div>
                                                            }
                                                        })}
                                                    </div>
                                                    <p class="slot-source">
                                                        {move || if onnx.get()[index].is_none() {
                                                            text.source_official
                                                        } else {
                                                            text.source_local
                                                        }}
                                                    </p>
                                                </article>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            } else {
                                let text = copy.get();
                                view! {
                                    <div class="checkpoint-card">
                                        <h3>{text.checkpoint_title}</h3>
                                        <p class="checkpoint-sub">{text.model}</p>
                                        <div class="slot-field">
                                            <button
                                                type="button"
                                                class="slot-select"
                                                aria-haspopup="listbox"
                                                aria-expanded=move || checkpoint_menu.get().to_string()
                                                on:click=move |_| {
                                                    set_menu.set(None);
                                                    set_checkpoint_menu.update(|open| *open = !*open);
                                                }
                                            >
                                                <span class="slot-select-label">
                                                    {move || match checkpoint.get() {
                                                        None => text.select_checkpoint.to_owned(),
                                                        Some(id) => models
                                                            .get()
                                                            .into_iter()
                                                            .find(|model| model.id == id)
                                                            .map(|model| model.name)
                                                            .unwrap_or(id),
                                                    }}
                                                </span>
                                                {glyph("M6 9l6 6 6-6")}
                                            </button>
                                            {move || checkpoint_menu.get().then(|| view! {
                                                <div class="menu-scrim" on:click=move |_| set_checkpoint_menu.set(false)></div>
                                            })}
                                            {move || checkpoint_menu.get().then(|| {
                                                let text = copy.get();
                                                let checkpoints: Vec<ModelRecord> = models
                                                    .get()
                                                    .into_iter()
                                                    .filter(|model| model.kind == ModelKind::Checkpoint)
                                                    .collect();
                                                view! {
                                                    <div class="slot-menu checkpoint-menu" role="listbox">
                                                        {if checkpoints.is_empty() {
                                                            view! {
                                                                <p class="slot-menu-empty">{text.no_checkpoints}</p>
                                                            }.into_any()
                                                        } else {
                                                            checkpoints.into_iter().map(|model| {
                                                                let id = model.id.clone();
                                                                view! {
                                                                    <button
                                                                        type="button"
                                                                        class="slot-menu-item"
                                                                        on:click=move |_| {
                                                                            set_checkpoint.set(Some(model.id.clone()));
                                                                            set_checkpoint_menu.set(false);
                                                                        }
                                                                    >
                                                                        <span class="slot-menu-check">
                                                                            {move || (checkpoint.get().as_deref() == Some(id.as_str())).then(|| glyph("M5 12l5 5L20 7"))}
                                                                        </span>
                                                                        <span>{model.name.clone()}</span>
                                                                    </button>
                                                                }
                                                            }).collect_view().into_any()
                                                        }}
                                                    </div>
                                                }
                                            })}
                                        </div>
                                        <div class="checkpoint-actions">
                                            <button type="button" class="link" on:click=move |_| set_panel.set(Panel::Models)>
                                                {glyph("M12 5v14M5 12h14")}
                                                {text.import_model}
                                            </button>
                                            <button type="button" class="link" on:click=move |_| set_panel.set(Panel::Models)>
                                                {glyph("M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z")}
                                                {text.browse_file}
                                            </button>
                                        </div>
                                    </div>
                                }.into_any()
                            }}

                            <div class="sim-advanced">
                                <button type="button" class="adv-toggle" on:click=move |_| set_advanced.update(|open| *open = !*open)>
                                    <span>{text.advanced_params}</span>
                                    <span class="adv-chevron" class:open=move || advanced.get()>
                                        {glyph("M6 9l6 6 6-6")}
                                    </span>
                                </button>

                                {move || advanced.get().then(|| {
                                    let text = copy.get();
                                    view! {
                                        <div class="adv-body">
                                            <div class="adv-section">
                                                <h4>{text.choose_project}</h4>
                                                <label class="adv-field">
                                                    <span>{text.rl_root}</span>
                                                    <input
                                                        type="text"
                                                        prop:value=move || rl_root.get()
                                                        placeholder=text.rl_root_hint
                                                        on:input=move |event| set_rl_root.set(event_target_value(&event))
                                                    />
                                                </label>
                                            </div>
                                            <label class="adv-field adv-colorway">
                                                <span>{text.colorway}</span>
                                                <select
                                                    class="adv-input"
                                                    prop:value=move || colorway.get()
                                                    on:change=move |event| set_colorway.set(event_target_value(&event))
                                                >
                                                    <option value="yellow">{text.color_yellow}</option>
                                                    <option value="blue">{text.color_blue}</option>
                                                    <option value="red">{text.color_red}</option>
                                                    <option value="green">{text.color_green}</option>
                                                </select>
                                            </label>

                                            <div class="adv-section">
                                                <h4>{text.scene_motion}</h4>
                                                <button
                                                    type="button"
                                                    class="adv-row"
                                                    on:click=move |_| set_scene_open.update(|open| *open = !*open)
                                                >
                                                    <span>{text.custom_scene}</span>
                                                    <span class="adv-chevron" class:open=move || scene_open.get()>
                                                        {glyph("M6 9l6 6 6-6")}
                                                    </span>
                                                </button>
                                                {move || scene_open.get().then(|| {
                                                    let text = copy.get();
                                                    view! {
                                                        <div class="adv-nested">
                                                            <label class="adv-field">
                                                                <span>{text.trusted_scene}</span>
                                                                <span class="adv-input-icon">
                                                                    <input
                                                                        type="text"
                                                                        prop:value=move || scene.get()
                                                                        placeholder=text.scene_path_hint
                                                                        on:input=move |event| set_scene.set(event_target_value(&event))
                                                                    />
                                                                    {glyph("M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z")}
                                                                </span>
                                                            </label>
                                                            <p class="adv-help">{text.scene_help}</p>
                                                        </div>
                                                    }
                                                })}
                                                <button
                                                    type="button"
                                                    class="adv-row"
                                                    on:click=move |_| set_speed_open.update(|open| *open = !*open)
                                                >
                                                    <span>{text.initial_speed}</span>
                                                    <span class="adv-chevron" class:open=move || speed_open.get()>
                                                        {glyph("M6 9l6 6 6-6")}
                                                    </span>
                                                </button>
                                                {move || speed_open.get().then(|| {
                                                    let text = copy.get();
                                                    view! {
                                                        <div class="adv-nested">
                                                            <label class="adv-field">
                                                                <span>{text.speed_x_label}</span>
                                                                <input
                                                                    type="number"
                                                                    step="0.05"
                                                                    prop:value=move || vel_x.get()
                                                                    on:input=move |event| set_vel_x.set(event_target_value(&event))
                                                                />
                                                            </label>
                                                            <label class="adv-field">
                                                                <span>{text.speed_y_label}</span>
                                                                <input
                                                                    type="number"
                                                                    step="0.05"
                                                                    prop:value=move || vel_y.get()
                                                                    on:input=move |event| set_vel_y.set(event_target_value(&event))
                                                                />
                                                            </label>
                                                            <label class="adv-field">
                                                                <span>{text.speed_yaw_label}</span>
                                                                <input
                                                                    type="number"
                                                                    step="0.05"
                                                                    prop:value=move || vel_yaw.get()
                                                                    on:input=move |event| set_vel_yaw.set(event_target_value(&event))
                                                                />
                                                            </label>
                                                            <p class="adv-help">{text.speed_help}</p>
                                                        </div>
                                                    }
                                                })}
                                                <label class="adv-check">
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || save_csv.get()
                                                        on:change=move |event| set_save_csv.set(event_target_checked(&event))
                                                    />
                                                    <span>{text.save_csv_track}</span>
                                                </label>
                                                <button type="button" class="adv-action" on:click=copy_command>
                                                    {text.copy_command}
                                                </button>
                                            </div>

                                            <div class="adv-section">
                                                <button
                                                    type="button"
                                                    class="adv-row"
                                                    on:click=move |_| set_record_open.update(|open| *open = !*open)
                                                >
                                                    <span>{text.record_section}</span>
                                                    <span class="adv-chevron" class:open=move || record_open.get()>
                                                        {glyph("M6 9l6 6 6-6")}
                                                    </span>
                                                </button>
                                                {move || record_open.get().then(|| {
                                                    let text = copy.get();
                                                    view! {
                                                        <div class="adv-nested">
                                                            <p class="adv-help">{text.record_help}</p>
                                                            {move || last_record.get().map(|record| view! {
                                                                <div class="adv-record">
                                                                    <p class="adv-record-title">{text.record_simulation}</p>
                                                                    <p>{text.record_project}{record.project}</p>
                                                                    <p>
                                                                        {format!("PID: {}；{}", record.pid, record.time)}
                                                                    </p>
                                                                    <p>{format!("{}{}；", text.record_exit, record.exit)}</p>
                                                                    <button
                                                                        type="button"
                                                                        class="adv-remove"
                                                                        on:click=move |_| set_last_record.set(None)
                                                                    >
                                                                        {text.verify_remove}
                                                                    </button>
                                                                </div>
                                                            })}
                                                        </div>
                                                    }
                                                })}
                                            </div>
                                        </div>
                                    }
                                })}
                            </div>

                            {move || error.get().map(|message| view! {
                                <p class="error-banner" role="alert">{message}</p>
                            })}
                        </div>

                        <footer class="sim-footer">
                            {move || (mode.get() == Mode::Onnx).then(|| view! {
                                <p class="sim-count">
                                    {format!(
                                        "{}{}{}{}",
                                        official_count.get(),
                                        text.slots_official,
                                        local_count.get(),
                                        text.slots_local,
                                    )}
                                </p>
                            })}
                            {move || (mode.get() == Mode::Checkpoint).then(|| view! { <span></span> })}
                            <div class="sim-actions">
                                {move || (mode.get() == Mode::Onnx).then(|| view! {
                                    <button type="button" class="link" on:click=restore>
                                        {text.restore_defaults}
                                    </button>
                                })}
                                <button
                                    type="button"
                                    class="primary"
                                    disabled=move || busy.get() || (mode.get() == Mode::Checkpoint && checkpoint.get().is_none())
                                    on:click=move |_| start(false)
                                >
                                    {glyph("M8 5.5v13l10.5-6.5Z")}
                                    {move || if busy.get() { text.starting_viewer } else { text.start_viewer }}
                                </button>
                            </div>
                        </footer>

                        {move || toast.get().map(|message| view! {
                            <div class="toast" role="status">
                                {glyph("M12 8v5M12 16h.01M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z")}
                                <span>{message}</span>
                            </div>
                        })}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

fn context(canvas: &HtmlCanvasElement) -> Option<CanvasRenderingContext2d> {
    canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|context| context.dyn_into::<CanvasRenderingContext2d>().ok())
}

async fn decode(payload: &FramePayload) -> std::result::Result<web_sys::ImageBitmap, String> {
    let window = web_sys::window().ok_or("no window")?;
    let binary = window
        .atob(&payload.jpeg)
        .map_err(|error| format!("base64: {error:?}"))?;
    let count = binary.chars().count() as u32;
    let bytes = js_sys::Uint8Array::new_with_length(count);
    for (index, character) in binary.chars().enumerate() {
        bytes.set_index(index as u32, character as u32 as u8);
    }
    let parts = js_sys::Array::new();
    parts.push(&bytes.buffer());
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)
        .map_err(|error| format!("blob: {error:?}"))?;
    let promise = window
        .create_image_bitmap_with_blob(&blob)
        .map_err(|error| format!("bitmap call: {error:?}"))?;
    let value = JsFuture::from(promise)
        .await
        .map_err(|error| format!("bitmap: {error:?}"))?;
    value
        .dyn_into()
        .map_err(|_| "not an ImageBitmap".to_owned())
}

fn json(value: impl Into<Value>) -> Value {
    value.into()
}
