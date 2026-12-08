//! The policy-simulation viewport and its controls.
//!
//! Frames arrive as JPEG events from `src-tauri`; they are decoded into an
//! image bitmap and painted into a canvas. Camera drags and wheel zooms are
//! sent back as six-double requests, and every control is a JSON command that
//! `studio_viewer.py` hands to the running policy.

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
    self, CameraInput, FramePayload, ViewerFacts, ViewerInput, ViewerRequest, ViewerStatus,
};
use crate::copy::catalog;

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

#[component]
pub fn SimViewer(
    locale: ReadSignal<Locale>,
    rl_root: ReadSignal<String>,
    set_rl_root: WriteSignal<String>,
) -> impl IntoView {
    let copy = Memo::new(move |_| catalog(locale.get()).simulate);
    let (walking, set_walking) = signal(String::new());
    let (standing, set_standing) = signal(String::new());
    let (checkpoint, set_checkpoint) = signal(String::new());
    let (task, set_task) = signal(String::new());
    let (scene, set_scene) = signal(String::new());
    let (save_csv, set_save_csv) = signal(String::new());
    let (colorway, set_colorway) = signal(String::new());
    let (record_seconds, set_record_seconds) = signal(String::new());
    let (vel_x, set_vel_x) = signal(String::new());
    let (vel_y, set_vel_y) = signal(String::new());
    let (vel_yaw, set_vel_yaw) = signal(String::new());
    let (new_cmd_obs, set_new_cmd_obs) = signal(false);
    let (no_bam, set_no_bam) = signal(true);
    let (facts, set_facts) = signal(Option::<ViewerFacts>::None);
    let (status, set_status) = signal(Option::<ViewerStatus>::None);
    let (frame, set_frame) = signal(Option::<FramePayload>::None);
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let (paused, set_paused) = signal(false);
    let (speed, set_speed) = signal(1.0_f64);
    let (drag, set_drag) = signal(Option::<(i32, i32, i32)>::None);
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let decoding = Rc::new(Cell::new(false));

    let start = move |_| {
        if busy.get() {
            return;
        }
        set_error.set(None);
        set_busy.set(true);
        set_paused.set(false);
        set_frame.set(None);
        let request = ViewerRequest {
            rl_root: rl_root.get(),
            walking: blank(walking.get()),
            standing: blank(standing.get()),
            checkpoint: blank(checkpoint.get()),
            task: blank(task.get()),
            scene: blank(scene.get()),
            save_csv: blank(save_csv.get()),
            record_seconds: count(record_seconds.get()),
            colorway: blank(colorway.get()),
            lin_vel_x: number(vel_x.get()),
            lin_vel_y: number(vel_y.get()),
            ang_vel_z: number(vel_yaw.get()),
            new_cmd_obs: new_cmd_obs.get(),
            no_bam: no_bam.get(),
            python: None,
        };
        spawn_local(async move {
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
                }
                Err(failure) => set_error.set(Some(failure.coded())),
            }
            set_busy.set(false);
        });
    };

    // One status poll feeds the log and the running state.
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

    // Frames are pushed by the shell; the handler lives for the page.
    {
        spawn_local(async move {
            let _ = api::listen_frames(move |payload| set_frame.set(Some(payload))).await;
        });
    }

    // Paint the newest frame. A slow decode drops the frames in between.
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

    let status_chip = move || {
        let text = copy.get();
        match status.get() {
            Some(state) if state.running => {
                let time = format!("{:.1}s", state.time);
                view! { <span class="chip static online">{time}</span> }.into_any()
            }
            Some(_) => view! { <span class="chip static">{text.down}</span> }.into_any(),
            None => ().into_any(),
        }
    };

    view! {
        <div class="card viewer-card">
            <div class="card-head">
                <h2>{move || copy.get().viewer}</h2>
                <p class="note">{move || copy.get().viewer_hint}</p>
                {status_chip}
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
                        <button
                            type="button"
                            class="secondary"
                            disabled=move || facts.get().is_none()
                            on:click=toggle_pause
                        >
                            {move || if paused.get() { copy.get().resume } else { copy.get().pause }}
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || facts.get().is_none()
                            on:click=reset_scene
                        >
                            {move || copy.get().reset_scene}
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || facts.get().is_none()
                            on:click=reset_pose
                        >
                            {move || copy.get().reset_pose}
                        </button>
                    </div>

                    <div class="control-group">
                        <h3>{move || copy.get().speed}</h3>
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
                        <h3>{move || copy.get().drive}</h3>
                        <div class="pad">
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(1.0), json(0.0), json(0.0)])>
                                {move || copy.get().forward}
                            </button>
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(-1.0), json(0.0), json(0.0)])>
                                {move || copy.get().back}
                            </button>
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(1.0)])>
                                {move || copy.get().left}
                            </button>
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(-1.0)])>
                                {move || copy.get().right}
                            </button>
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(0.5), json(0.0)])>
                                {move || copy.get().turn_left}
                            </button>
                            <button type="button" class="chip" on:click=move |_| send("drive", vec![json(0.0), json(-0.5), json(0.0)])>
                                {move || copy.get().turn_right}
                            </button>
                            <button type="button" class="chip static" on:click=move |_| send("drive", vec![json(0.0), json(0.0), json(0.0)])>
                                {move || copy.get().halt}
                            </button>
                            <button type="button" class="chip" on:click=push>
                                {move || copy.get().push}
                            </button>
                        </div>
                    </div>

                    <div class="control-group">
                        <h3>{move || copy.get().pose}</h3>
                        <div class="pose-grid">
                            {[
                                ("bodyHeight", "body_height"),
                                ("bodyPitch", "body_pitch"),
                                ("bodyRoll", "body_roll"),
                                ("bodyYaw", "body_yaw"),
                                ("headNeck", "head_neck"),
                                ("headPitch", "head_pitch"),
                                ("headYaw", "head_yaw"),
                                ("headRoll", "head_roll"),
                            ].into_iter().map(|(axis, label)| {
                                let text = copy.get();
                                let name = match label {
                                    "body_height" => text.body_height,
                                    "body_pitch" => text.body_pitch,
                                    "body_roll" => text.body_roll,
                                    "body_yaw" => text.body_yaw,
                                    "head_neck" => text.head_neck,
                                    "head_pitch" => text.head_pitch,
                                    "head_yaw" => text.head_yaw,
                                    _ => text.head_roll,
                                };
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

            <form class="fields viewer-fields" on:submit=move |event: leptos::ev::SubmitEvent| {
                event.prevent_default();
                start(());
            }>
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
                    <span>{move || copy.get().checkpoint}</span>
                    <input
                        type="text"
                        prop:value=move || checkpoint.get()
                        placeholder=move || copy.get().checkpoint_hint
                        on:input=move |event| set_checkpoint.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().task}</span>
                    <input
                        type="text"
                        prop:value=move || task.get()
                        placeholder=move || copy.get().task_hint
                        on:input=move |event| set_task.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().walking}</span>
                    <input
                        type="text"
                        prop:value=move || walking.get()
                        placeholder=move || copy.get().onnx_hint
                        on:input=move |event| set_walking.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().standing}</span>
                    <input
                        type="text"
                        prop:value=move || standing.get()
                        placeholder=move || copy.get().onnx_hint
                        on:input=move |event| set_standing.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().custom_scene}</span>
                    <input
                        type="text"
                        prop:value=move || scene.get()
                        placeholder=move || copy.get().custom_scene_hint
                        on:input=move |event| set_scene.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().save_csv}</span>
                    <input
                        type="text"
                        prop:value=move || save_csv.get()
                        placeholder=move || copy.get().save_csv_hint
                        on:input=move |event| set_save_csv.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().colorway}</span>
                    <input
                        type="text"
                        prop:value=move || colorway.get()
                        placeholder=move || copy.get().colorway_hint
                        on:input=move |event| set_colorway.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().record_seconds}</span>
                    <input
                        type="number"
                        min="0"
                        prop:value=move || record_seconds.get()
                        placeholder=move || copy.get().record_seconds_hint
                        on:input=move |event| set_record_seconds.set(event_target_value(&event))
                    />
                </label>
                <label class="field">
                    <span>{move || copy.get().initial_velocity_x}</span>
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
                    <span>{move || copy.get().initial_velocity_y}</span>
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
                    <span>{move || copy.get().initial_velocity_yaw}</span>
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
                        <span>{move || copy.get().new_cmd_obs}</span>
                    </label>
                    <label class="check">
                        <input
                            type="checkbox"
                            prop:checked=move || no_bam.get()
                            on:change=move |event| set_no_bam.set(event_target_checked(&event))
                        />
                        <span>{move || copy.get().no_bam}</span>
                    </label>
                </div>
                <p class="note field-note">{move || copy.get().velocity_hint}</p>

                <div class="form-actions">
                    {move || if facts.get().is_some() {
                        view! {
                            <button type="button" class="secondary" disabled=move || busy.get() on:click=stop>
                                {move || copy.get().stop_viewer}
                            </button>
                        }.into_any()
                    } else {
                        view! {
                            <button type="submit" class="primary" disabled=move || busy.get()>
                                {move || if busy.get() { copy.get().starting_viewer } else { copy.get().start_viewer }}
                            </button>
                        }.into_any()
                    }}
                    <button
                        type="button"
                        class="ghost"
                        disabled=move || facts.get().is_none()
                        on:click=copy_command
                    >
                        {move || copy.get().copy_command}
                    </button>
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
            </form>

            <div class="card-head">
                <h2>{move || copy.get().viewer_logs}</h2>
            </div>
            {move || match status.get() {
                Some(state) if !state.logs.is_empty() => view! {
                    <pre class="logs viewer-log">{state.logs.join("\n")}</pre>
                }.into_any(),
                _ => view! { <p class="note">{move || copy.get().no_logs}</p> }.into_any(),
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
