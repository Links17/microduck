//! The policy simulation console.
//!
//! The screen follows the robot's six policy slots: walking, standing,
//! sit/stand, ground pick and both kicks. A slot binds a model from the local
//! library (ONNX or a `.pt` checkpoint); starting resolves the ids to files and
//! hands them to the offscreen viewer. Frames come back as `sim-frame` events.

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Slot {
    Walking,
    Standing,
    SitStand,
    GroundPick,
    KickLeft,
    KickRight,
}

impl Slot {
    const ALL: [Self; 6] = [
        Self::Walking,
        Self::Standing,
        Self::SitStand,
        Self::GroundPick,
        Self::KickLeft,
        Self::KickRight,
    ];

    fn index(self) -> usize {
        match self {
            Self::Walking => 0,
            Self::Standing => 1,
            Self::SitStand => 2,
            Self::GroundPick => 3,
            Self::KickLeft => 4,
            Self::KickRight => 5,
        }
    }

    fn basic(self) -> bool {
        matches!(self, Self::Walking | Self::Standing)
    }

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

    fn matches(self, task: &str) -> bool {
        let task = task.to_ascii_lowercase();
        match self {
            Self::Walking => task.contains("walk") || task.contains("velocity"),
            Self::Standing => task.contains("stand") && !task.contains("sit"),
            Self::SitStand => task.contains("sit"),
            Self::GroundPick => task.contains("pick"),
            Self::KickLeft => {
                (task.contains("kick") || task.contains("ball")) && task.contains("left")
            }
            Self::KickRight => {
                (task.contains("kick") || task.contains("ball")) && task.contains("right")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tab {
    Onnx,
    Checkpoint,
}

impl Tab {
    fn kind(self) -> ModelKind {
        match self {
            Self::Onnx => ModelKind::Onnx,
            Self::Checkpoint => ModelKind::Checkpoint,
        }
    }
}

fn defaults(models: &[ModelRecord], kind: ModelKind) -> Vec<String> {
    Slot::ALL
        .into_iter()
        .map(|slot| {
            models
                .iter()
                .find(|model| {
                    model.kind == kind
                        && model.task.as_deref().is_some_and(|task| slot.matches(task))
                })
                .map(|model| model.id.clone())
                .unwrap_or_default()
        })
        .collect()
}

fn blank(value: String) -> Option<String> {
    let value = value.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn number(value: String) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn count(value: String) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

fn slot_art(slot: Slot) -> impl IntoView {
    view! {
        <svg viewBox="0 0 96 96" aria-hidden="true">
            <path class="duck-tail" d="M22 50 L4 38 L16 64 Z" />
            <ellipse class="duck-body" cx="46" cy="58" rx="28" ry="20" />
            <circle class="duck-head" cx="68" cy="34" r="16" />
            <path class="duck-beak" d="M81 31 L96 36 L81 42 Z" />
            <circle class="duck-eye" cx="72" cy="30" r="2.2" />
            <rect class="duck-leg" x="36" y="74" width="6" height="13" rx="3" />
            <rect class="duck-leg" x="52" y="74" width="6" height="13" rx="3" />
            {match slot {
                Slot::KickLeft => {
                    view! { <circle class="slot-ball" cx="12" cy="80" r="7" /> }.into_any()
                }
                Slot::KickRight => {
                    view! { <circle class="slot-ball" cx="84" cy="80" r="7" /> }.into_any()
                }
                Slot::GroundPick => {
                    view! { <rect class="slot-prop" x="70" y="78" width="14" height="10" rx="2" /> }
                        .into_any()
                }
                _ => ().into_any(),
            }}
        </svg>
    }
}

#[component]
pub fn SimViewer(
    locale: ReadSignal<Locale>,
    rl_root: ReadSignal<String>,
    set_rl_root: WriteSignal<String>,
    set_panel: WriteSignal<Panel>,
) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).simulate);
    let (tab, set_tab) = signal(Tab::Onnx);
    let (models, set_models) = signal(Vec::<ModelRecord>::new());
    let (onnx_slots, set_onnx_slots) = signal(vec![String::new(); 6]);
    let (checkpoint_slots, set_checkpoint_slots) = signal(vec![String::new(); 6]);
    let (checkpoint_tasks, set_checkpoint_tasks) = signal(vec![String::new(); 6]);
    let (scene, set_scene) = signal(String::new());
    let (save_csv, set_save_csv) = signal(String::new());
    let (colorway, set_colorway) = signal(String::new());
    let (record_seconds, set_record_seconds) = signal(String::new());
    let (vel_x, set_vel_x) = signal(String::new());
    let (vel_y, set_vel_y) = signal(String::new());
    let (vel_yaw, set_vel_yaw) = signal(String::new());
    let (new_cmd_obs, set_new_cmd_obs) = signal(true);
    let (no_bam, set_no_bam) = signal(true);
    let (facts, set_facts) = signal(Option::<ViewerFacts>::None);
    let (status, set_status) = signal(Option::<ViewerStatus>::None);
    let (frame, set_frame) = signal(Option::<FramePayload>::None);
    let (active, set_active) = signal([false; 6]);
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let (paused, set_paused) = signal(false);
    let (speed, set_speed) = signal(1.0_f64);
    let (drag, set_drag) = signal(Option::<(i32, i32, i32)>::None);
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let decoding = Rc::new(Cell::new(false));

    let selected = Memo::new(move |_| match tab.get() {
        Tab::Onnx => onnx_slots.get(),
        Tab::Checkpoint => checkpoint_slots.get(),
    });
    let bound = Memo::new(move |_| selected.get().iter().filter(|id| !id.is_empty()).count());
    let visible = Memo::new(move |_| {
        let kind = tab.get().kind();
        models
            .get()
            .into_iter()
            .filter(|model| model.kind == kind)
            .collect::<Vec<_>>()
    });

    spawn_local(async move {
        if let Ok(list) = api::models_list(None).await {
            set_onnx_slots.set(defaults(&list, ModelKind::Onnx));
            set_checkpoint_slots.set(defaults(&list, ModelKind::Checkpoint));
            set_models.set(list);
        }
    });

    let choose = move |index: usize, value: String| {
        if tab.get_untracked() == Tab::Onnx {
            set_onnx_slots.update(|slots| slots[index] = value);
        } else {
            set_checkpoint_slots.update(|slots| slots[index] = value);
        }
    };
    let restore = move |_| {
        if tab.get_untracked() == Tab::Onnx {
            set_onnx_slots.set(defaults(&models.get_untracked(), ModelKind::Onnx));
        } else {
            set_checkpoint_slots.set(defaults(&models.get_untracked(), ModelKind::Checkpoint));
        }
    };

    let start = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        let picked: Vec<(usize, String)> = selected
            .get()
            .into_iter()
            .enumerate()
            .filter(|(_, id)| !id.is_empty())
            .collect();
        if picked.is_empty() {
            set_error.set(Some(copy.get().bind_first.to_owned()));
            return;
        }
        set_busy.set(true);
        set_paused.set(false);
        set_frame.set(None);
        set_active.set([
            picked.iter().any(|(index, _)| *index == 0),
            picked.iter().any(|(index, _)| *index == 1),
            picked.iter().any(|(index, _)| *index == 2),
            picked.iter().any(|(index, _)| *index == 3),
            picked.iter().any(|(index, _)| *index == 4),
            picked.iter().any(|(index, _)| *index == 5),
        ]);
        let rl_root = rl_root.get();
        let scene = blank(scene.get());
        let save_csv = blank(save_csv.get());
        let record_seconds = count(record_seconds.get());
        let colorway = blank(colorway.get());
        let lin_vel_x = number(vel_x.get());
        let lin_vel_y = number(vel_y.get());
        let ang_vel_z = number(vel_yaw.get());
        let new_cmd_obs = new_cmd_obs.get();
        let no_bam = no_bam.get();
        let tasks = checkpoint_tasks.get();
        spawn_local(async move {
            let ids: Vec<String> = picked.iter().map(|(_, id)| id.clone()).collect();
            let resolved = match api::models_resolve(ids).await {
                Ok(models) => models,
                Err(failure) => {
                    set_error.set(Some(failure.coded()));
                    set_busy.set(false);
                    return;
                }
            };
            let mut slots = ViewerSlots::default();
            for ((index, _), model) in picked.iter().zip(resolved) {
                let override_task = blank(tasks.get(*index).cloned().unwrap_or_default());
                slots.set(*index, slot_of(model, override_task));
            }
            let request = ViewerRequest {
                rl_root,
                slots,
                scene,
                save_csv,
                record_seconds,
                colorway,
                lin_vel_x,
                lin_vel_y,
                ang_vel_z,
                new_cmd_obs,
                no_bam,
                python: None,
            };
            match api::viewer_start(request).await {
                Ok(started) => {
                    set_facts.set(Some(started));
                    match api::viewer_status().await {
                        Ok(state) => set_status.set(Some(state)),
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
        set_busy.set(true);
        spawn_local(async move {
            match api::viewer_stop().await {
                Ok(()) => {
                    set_facts.set(None);
                    set_status.set(None);
                    set_frame.set(None);
                    set_paused.set(false);
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_busy.set(false);
        });
    };

    {
        let poll = set_interval(
            move || {
                spawn_local(async move {
                    if facts.get_untracked().is_some() {
                        match api::viewer_status().await {
                            Ok(state) => set_status.set(Some(state)),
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
        spawn_local(async move {
            let _ = api::listen_frames(move |payload| set_frame.set(Some(payload))).await;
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

    let send = move |command: &'static str, args: Vec<Value>| {
        if facts.get_untracked().is_none() {
            return;
        }
        spawn_local(async move {
            let input = ViewerInput {
                command: command.to_owned(),
                args,
            };
            if let Err(failure) = api::viewer_input(input).await {
                set_error.set(Some(failure.coded()));
            }
        });
    };

    let toggle_pause = move |_| {
        set_paused.update(|paused| *paused = !*paused);
        send("key", vec![Value::String("t".to_owned())]);
    };
    let reset_scene = move |_| send("reset", vec![]);
    let reset_pose = move |_| send("poseReset", vec![]);
    let push = move |_| send("push", vec![json(8.0), json(30.0), json(90.0), json(300.0)]);
    let reset_camera = move |_| {
        spawn_local(async move {
            let _ = api::viewer_camera(CameraInput {
                reset: true,
                ..CameraInput::default()
            })
            .await;
        });
    };
    let copy_command = move |_| {
        let Some(command) = facts.get().map(|facts| facts.command) else {
            return;
        };
        spawn_local(async move {
            let Some(window) = web_sys::window() else {
                return;
            };
            let clipboard = window.navigator().clipboard();
            let _ = JsFuture::from(clipboard.write_text(&command)).await;
        });
    };

    let drag_move = move |event: web_sys::PointerEvent| {
        let Some((button, x, y)) = drag.get() else {
            return;
        };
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

    view! {
        <div class="sim-console">
            <header class="sim-head">
                <div>
                    <p class="kicker">{move || Panel::Simulate.number()}</p>
                    <h1>{move || copy.get().sim_title}</h1>
                </div>
                <button
                    type="button"
                    class="ghost"
                    on:click=move |_| set_panel.set(Panel::Models)
                >
                    {move || copy.get().manage_models}
                </button>
            </header>

            {move || if facts.get().is_some() {
                let text = copy.get();
                view! {
                    <div class="sim-live">
                        <div class="card viewer-card">
                            <div class="card-head">
                                <h2>{text.viewer}</h2>
                                <p class="note">{text.viewer_hint}</p>
                                {move || match status.get() {
                                    Some(state) if state.running => {
                                        let time = format!("{:.1}s", state.time);
                                        view! { <span class="chip static online">{time}</span> }.into_any()
                                    }
                                    Some(_) => view! { <span class="chip static">{text.down}</span> }.into_any(),
                                    None => ().into_any(),
                                }}
                            </div>

                            <div class="viewer-grid">
                                <div class="viewport">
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
                                        <p class="viewport-empty">{move || copy.get().no_frame}</p>
                                    })}
                                </div>

                                <div class="viewer-controls">
                                    <div class="control-row">
                                        <button type="button" class="ghost" on:click=toggle_pause>
                                            {move || if paused.get() { text.resume } else { text.pause }}
                                        </button>
                                        <button type="button" class="ghost" on:click=reset_scene>
                                            {text.reset_scene}
                                        </button>
                                        <button type="button" class="ghost" on:click=reset_pose>
                                            {text.reset_pose}
                                        </button>
                                    </div>

                                    <div class="control-group">
                                        <h3>{text.speed}</h3>
                                        <div class="chips">
                                            {[0.25_f64, 0.5, 1.0, 2.0].into_iter().map(|value| {
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="chip"
                                                        class:active=move || (speed.get() - value).abs() < 0.01
                                                        on:click=move |_| {
                                                            set_speed.set(value);
                                                            send("speed", vec![json(value)]);
                                                        }
                                                    >
                                                        {format!("{value}×")}
                                                    </button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>

                                    <div class="control-group">
                                        <h3>{text.drive}</h3>
                                        <div class="pad">
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(1.0), json(0.0), json(0.0)])>
                                                {text.forward}
                                            </button>
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(-1.0), json(0.0), json(0.0)])>
                                                {text.back}
                                            </button>
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(1.0)])>
                                                {text.left}
                                            </button>
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(-1.0)])>
                                                {text.right}
                                            </button>
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.5), json(0.0)])>
                                                {text.turn_left}
                                            </button>
                                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(-0.5), json(0.0)])>
                                                {text.turn_right}
                                            </button>
                                            <button type="button" class="chip static" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(0.0)])>
                                                {text.halt}
                                            </button>
                                            <button type="button" class="chip" on:click=push>
                                                {text.push}
                                            </button>
                                        </div>
                                    </div>

                                    <div class="control-group">
                                        <h3>{text.behaviors}</h3>
                                        <div class="chips">
                                            {[
                                                (3, "g", text.ground_pick_action),
                                                (2, "y", text.sit_action),
                                                (4, "k", text.kick_left_action),
                                                (5, "l", text.kick_right_action),
                                            ].into_iter().map(|(index, key, label)| {
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="chip"
                                                        disabled=move || !active.get()[index]
                                                        on:click=move |_| send("key", vec![Value::String(key.to_owned())])
                                                    >
                                                        {label}
                                                    </button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>

                                    <div class="control-group">
                                        <h3>{text.pose}</h3>
                                        <div class="pose-grid">
                                            {[
                                                ("bodyHeight", text.body_height),
                                                ("bodyPitch", text.body_pitch),
                                                ("bodyRoll", text.body_roll),
                                                ("bodyYaw", text.body_yaw),
                                                ("headNeck", text.head_neck),
                                                ("headPitch", text.head_pitch),
                                                ("headYaw", text.head_yaw),
                                                ("headRoll", text.head_roll),
                                            ].into_iter().map(|(axis, name)| {
                                                let minus = axis.to_owned();
                                                let plus = axis.to_owned();
                                                view! {
                                                    <div class="pose-row">
                                                        <span>{name}</span>
                                                        <button type="button" class="chip" on:click=move |_| {
                                                            send("pose", vec![Value::String(minus.clone()), json(-1.0)]);
                                                        }>"−"</button>
                                                        <button type="button" class="chip" on:click=move |_| {
                                                            send("pose", vec![Value::String(plus.clone()), json(1.0)]);
                                                        }>"+"</button>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>
                                </div>
                            </div>
                        </div>

                        <div class="card logs-card">
                            <div class="card-head">
                                <h2>{text.viewer_logs}</h2>
                                <button type="button" class="ghost" on:click=copy_command>
                                    {text.copy_command}
                                </button>
                            </div>
                            {move || match status.get() {
                                Some(state) if !state.logs.is_empty() => view! {
                                    <pre class="logs viewer-log">{state.logs.join("\n")}</pre>
                                }.into_any(),
                                _ => view! { <p class="note">{move || copy.get().no_logs}</p> }.into_any(),
                            }}
                        </div>

                        {move || facts.get().map(|facts| view! {
                            <p class="endpoint">{format!("pid {} · {}x{}", facts.pid, facts.width, facts.height)}</p>
                        })}
                        {move || error.get().map(|message| view! {
                            <p class="error-banner" role="alert">{message}</p>
                        })}
                        {move || status.get().and_then(|status| status.error).map(|message| view! {
                            <p class="error-banner" role="alert">{message}</p>
                        })}

                        <footer class="sim-footer">
                            <p class="note">{move || copy.get().viewer_hint}</p>
                            <button
                                type="button"
                                class="secondary"
                                disabled=move || busy.get()
                                on:click=stop
                            >
                                {move || if busy.get() { copy.get().stopping } else { copy.get().stop_viewer }}
                            </button>
                        </footer>
                    </div>
                }.into_any()
            } else {
                let text = copy.get();
                view! {
                    <div class="sim-picker">
                        <div class="sim-bar">
                            <p class="note sim-note">{text.official_missing}</p>
                            <div class="segmented" role="tablist">
                                <button
                                    type="button"
                                    role="tab"
                                    class="segment"
                                    class:active=move || tab.get() == Tab::Onnx
                                    aria-selected=move || (tab.get() == Tab::Onnx).to_string()
                                    on:click=move |_| set_tab.set(Tab::Onnx)
                                >
                                    {text.tab_onnx}
                                </button>
                                <button
                                    type="button"
                                    role="tab"
                                    class="segment"
                                    class:active=move || tab.get() == Tab::Checkpoint
                                    aria-selected=move || (tab.get() == Tab::Checkpoint).to_string()
                                    on:click=move |_| set_tab.set(Tab::Checkpoint)
                                >
                                    {text.tab_checkpoint}
                                </button>
                            </div>
                        </div>

                        <div class="slot-grid">
                            {Slot::ALL.into_iter().map(|slot| {
                                let index = slot.index();
                                view! {
                                    <article class="slot-card">
                                        <div class="slot-top">
                                            <div class="slot-art">{slot_art(slot)}</div>
                                            <span class="slot-kind">
                                                {if slot.basic() { text.slot_basic } else { text.slot_action }}
                                            </span>
                                        </div>
                                        <h3>{slot.name(&text)}</h3>
                                        <p class="slot-hint">{slot.hint(&text)}</p>
                                        <select
                                            class="slot-select"
                                            aria-label=slot.name(&text)
                                            prop:value=move || selected.get()[index].clone()
                                            on:change=move |event| choose(index, event_target_value(&event))
                                        >
                                            <option value="">{text.select_model}</option>
                                            {move || visible.get().into_iter().map(|model| {
                                                view! {
                                                    <option value=model.id.clone()>{model.name.clone()}</option>
                                                }
                                            }).collect_view()}
                                        </select>
                                        {move || (tab.get() == Tab::Checkpoint && !selected.get()[index].is_empty()).then(|| view! {
                                            <input
                                                type="text"
                                                class="slot-task"
                                                placeholder=text.task_hint
                                                prop:value=move || checkpoint_tasks.get()[index].clone()
                                                on:input=move |event| {
                                                    let value = event_target_value(&event);
                                                    set_checkpoint_tasks.update(|tasks| tasks[index] = value);
                                                }
                                            />
                                        })}
                                        <p class="slot-source">
                                            {move || {
                                                let text = copy.get();
                                                if selected.get()[index].is_empty() {
                                                    text.source_none
                                                } else {
                                                    text.source_local
                                                }
                                            }}
                                        </p>
                                    </article>
                                }
                            }).collect_view()}
                        </div>

                        <details class="advanced">
                            <summary>{text.advanced_params}</summary>
                            <div class="fields viewer-fields">
                                <label class="field">
                                    <span>{text.rl_root}</span>
                                    <input
                                        type="text"
                                        prop:value=move || rl_root.get()
                                        placeholder=text.rl_root_hint
                                        on:input=move |event| set_rl_root.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.custom_scene}</span>
                                    <input
                                        type="text"
                                        prop:value=move || scene.get()
                                        placeholder=text.custom_scene_hint
                                        on:input=move |event| set_scene.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.colorway}</span>
                                    <input
                                        type="text"
                                        prop:value=move || colorway.get()
                                        placeholder=text.colorway_hint
                                        on:input=move |event| set_colorway.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.record_seconds}</span>
                                    <input
                                        type="number"
                                        prop:value=move || record_seconds.get()
                                        placeholder=text.record_seconds_hint
                                        on:input=move |event| set_record_seconds.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.save_csv}</span>
                                    <input
                                        type="text"
                                        prop:value=move || save_csv.get()
                                        placeholder=text.save_csv_hint
                                        on:input=move |event| set_save_csv.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.initial_velocity_x}</span>
                                    <input
                                        type="number"
                                        step="0.05"
                                        min="-0.2"
                                        max="0.2"
                                        prop:value=move || vel_x.get()
                                        on:input=move |event| set_vel_x.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.initial_velocity_y}</span>
                                    <input
                                        type="number"
                                        step="0.05"
                                        min="-0.1"
                                        max="0.1"
                                        prop:value=move || vel_y.get()
                                        on:input=move |event| set_vel_y.set(event_target_value(&event))
                                    />
                                </label>
                                <label class="field">
                                    <span>{text.initial_velocity_yaw}</span>
                                    <input
                                        type="number"
                                        step="0.05"
                                        min="-0.5"
                                        max="0.5"
                                        prop:value=move || vel_yaw.get()
                                        on:input=move |event| set_vel_yaw.set(event_target_value(&event))
                                    />
                                </label>
                                <div class="field checks">
                                    <label class="check">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || new_cmd_obs.get()
                                            on:change=move |event| set_new_cmd_obs.set(event_target_checked(&event))
                                        />
                                        <span>{text.new_cmd_obs}</span>
                                    </label>
                                    <label class="check">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || no_bam.get()
                                            on:change=move |event| set_no_bam.set(event_target_checked(&event))
                                        />
                                        <span>{text.no_bam}</span>
                                    </label>
                                </div>
                                <p class="note field-note">{text.velocity_hint}</p>
                            </div>
                        </details>

                        {move || error.get().map(|message| view! {
                            <p class="error-banner" role="alert">{message}</p>
                        })}

                        <footer class="sim-footer">
                            <p class="note">
                                {move || {
                                    let text = copy.get();
                                    let bound = bound.get();
                                    let unbound = 6 - bound;
                                    format!("{bound}{}{unbound}{}", text.slots_bound, text.slots_unbound)
                                }}
                            </p>
                            <div class="sim-footer-actions">
                                <button type="button" class="ghost" on:click=restore>
                                    {text.restore_defaults}
                                </button>
                                <button
                                    type="button"
                                    class="primary"
                                    disabled=move || busy.get() || bound.get() == 0
                                    on:click=start
                                >
                                    {move || if busy.get() { copy.get().starting_viewer } else { copy.get().start_viewer }}
                                </button>
                            </div>
                        </footer>
                    </div>
                }.into_any()
            }}
        </div>
    }
}

fn slot_of(model: ResolvedModel, task: Option<String>) -> ViewerSlot {
    ViewerSlot {
        path: model.path,
        task: if model.kind == ModelKind::Checkpoint {
            task.or(model.task)
        } else {
            None
        },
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
