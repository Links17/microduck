//! The Connect panel: the one shell panel with a real action.
//!
//! Its state is the session table in `src-tauri`; its live numbers are the
//! `robot-state` events. Everything else on this page is derived from a typed
//! `robot.policies` / `robot.skills` read.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{
    ConnectRequest, IntentRequest, PolicySummary, RobotStateView, SessionFacts, SkillEdit,
    SkillSummary, TransportKind,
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
    trajectory: WriteSignal<Vec<[f64; 2]>>,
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
                trajectory.set(Vec::new());
                error.set(None);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
        busy.set(false);
    });
}

/// `None` is malformed; `Some(None)` is an omitted field.
fn parse_duration(raw: &str) -> Option<Option<f64>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(None);
    }
    raw.parse::<f64>()
        .ok()
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .map(Some)
}

/// `None` is malformed; `Some(None)` is an omitted field.
fn parse_command(raw: &str) -> Option<Option<[f64; 3]>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(None);
    }
    let values: Option<Vec<f64>> = raw
        .split(',')
        .map(str::trim)
        .map(|part| part.parse::<f64>().ok().filter(|value| value.is_finite()))
        .collect();
    let values = values.filter(|values| values.len() == 3)?;
    Some(Some([values[0], values[1], values[2]]))
}

fn edit_skill(
    request: SkillEdit,
    error: WriteSignal<Option<String>>,
    note: WriteSignal<Option<String>>,
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
    locale: ReadSignal<Locale>,
) {
    spawn_local(async move {
        match crate::api::set_skill(request).await {
            Ok(outcome) => {
                note.set(Some(outcome.reason.unwrap_or_else(|| {
                    catalog(locale.get()).connect.accepted.to_owned()
                })));
                refresh_robot(policies, skills, error);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
    });
}

fn remove_skill(
    name: String,
    error: WriteSignal<Option<String>>,
    note: WriteSignal<Option<String>>,
    policies: WriteSignal<Option<PolicySummary>>,
    skills: WriteSignal<Option<Vec<SkillSummary>>>,
    locale: ReadSignal<Locale>,
) {
    spawn_local(async move {
        match crate::api::remove_skill(name).await {
            Ok(outcome) => {
                note.set(Some(outcome.reason.unwrap_or_else(|| {
                    catalog(locale.get()).connect.accepted.to_owned()
                })));
                refresh_robot(policies, skills, error);
            }
            Err(failure) => error.set(Some(failure.coded())),
        }
    });
}

/// Fit the path into a 100×100 viewBox, with a margin and the y axis flipped
/// so forward is up. A single point sits in the middle.
fn plot(points: &[[f64; 2]]) -> (String, Option<(f64, f64)>) {
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for [x, y] in points {
        min_x = min_x.min(*x);
        max_x = max_x.max(*x);
        min_y = min_y.min(*y);
        max_y = max_y.max(*y);
    }
    let span_x = (max_x - min_x).max(0.25);
    let span_y = (max_y - min_y).max(0.25);
    let scale = 84.0 / span_x.max(span_y);
    let center_x = (min_x + max_x) / 2.0;
    let center_y = (min_y + max_y) / 2.0;
    let placed: Vec<(f64, f64)> = points
        .iter()
        .map(|[x, y]| (50.0 + (x - center_x) * scale, 50.0 - (y - center_y) * scale))
        .collect();
    let polyline = placed
        .iter()
        .map(|(x, y)| format!("{x:.2},{y:.2}"))
        .collect::<Vec<_>>()
        .join(" ");
    (polyline, placed.last().copied())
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
    let (trajectory, set_trajectory) = signal(Vec::<[f64; 2]>::new());
    let (skill_name, set_skill_name) = signal(String::new());
    let (skill_duration, set_skill_duration) = signal(String::new());
    let (skill_path, set_skill_path) = signal(String::new());
    let (skill_command, set_skill_command) = signal(String::new());

    Effect::new(move |_| {
        let Some(state) = robot_state.get() else {
            return;
        };
        let point = [state.odom.position[0], state.odom.position[1]];
        if !point[0].is_finite() || !point[1].is_finite() {
            return;
        }
        set_trajectory.update(|points| {
            let moved = points.last().is_none_or(|last| {
                let dx = last[0] - point[0];
                let dy = last[1] - point[1];
                dx * dx + dy * dy > 1e-6
            });
            if moved {
                points.push(point);
            }
            if points.len() > 3000 {
                let excess = points.len() - 3000;
                points.drain(0..excess);
            }
        });
    });

    let nearby = RwSignal::new(None::<crate::api::ScanReport>);
    let scanning = RwSignal::new(false);
    let scan = move |_| {
        if scanning.get_untracked() {
            return;
        }
        scanning.set(true);
        nearby.set(None);
        set_error.set(None);
        spawn_local(async move {
            match crate::api::nearby_robots().await{
                Ok(robots)=>nearby.set(Some(robots)),
                Err(e)=>set_error.set(Some(format!("{} · {}",locale.get().pick("检查系统设置中的蓝牙及 Studio 的蓝牙权限，或手动输入 IP","Check Bluetooth and Studio’s Bluetooth permission, or enter the IP manually"),e.coded())))
            }
            scanning.set(false);
        });
    };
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
        set_trajectory.set(Vec::new());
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
            set_trajectory,
            set_busy,
            set_error,
        );
    };

    let refresh = move |_| {
        set_error.set(None);
        set_note.set(None);
        refresh_robot(set_policies, set_skills, set_error);
    };

    let save_custom_skill = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let text = catalog(locale.get_untracked()).connect;
        let name = skill_name.get().trim().to_owned();
        if name.is_empty() {
            set_error.set(Some(text.skill_name.to_owned()));
            return;
        }
        let Some(duration) = parse_duration(&skill_duration.get()) else {
            set_error.set(Some(text.skill_invalid.to_owned()));
            return;
        };
        let Some(command) = parse_command(&skill_command.get()) else {
            set_error.set(Some(text.skill_invalid.to_owned()));
            return;
        };
        let path = skill_path.get().trim().to_owned();
        set_error.set(None);
        edit_skill(
            SkillEdit {
                name,
                path: (!path.is_empty()).then_some(path),
                duration,
                command,
            },
            set_error,
            set_note,
            set_policies,
            set_skills,
            locale,
        );
    };

    let remove_custom_skill = move |_| {
        let text = catalog(locale.get_untracked()).connect;
        let name = skill_name.get().trim().to_owned();
        if name.is_empty() {
            set_error.set(Some(text.skill_name.to_owned()));
            return;
        }
        set_error.set(None);
        remove_skill(name, set_error, set_note, set_policies, set_skills, locale);
    };

    view! {
        <section class="panel robot-connect" class:discovering=move||session.get().is_none()>
            <div class="panel-head">
                <span class="kicker">{Panel::Connect.number()}</span>
                <h1>{move || sheet.get().title}</h1>
                <p class="summary">{move || sheet.get().summary}</p>
            </div>

            <div class="connect-grid">
                <form class="card connect-form" on:submit=submit>
                    {move || (session.get().is_none() && kind.get()==TransportKind::Lan).then(||view!{
                        <div class="nearby-robots" aria-live="polite">
                        <button type="button" class="primary" disabled=move ||scanning.get()||busy.get() on:click=scan>{move ||if scanning.get(){locale.get().pick("正在查找附近的 Microduck…","Finding nearby Microducks…")}else{locale.get().pick("查找附近的 Microduck","Find nearby Microducks")}}</button>
                        <p class="note">{move||locale.get().pick("打开机器人电源并靠近 Mac。查找机器人无需配置 Wi-Fi。","Power on the robot near your Mac. Discovery works before Wi-Fi setup.")}</p>
                        {move||nearby.get().map(|report|if report.robots.is_empty(){
                            let l=locale.get();
                            let message=if report.devices==0{l.pick("没有收到蓝牙广播。请检查 Mac 蓝牙开关和 Studio 的蓝牙权限。","No BLE devices were reported. Check Bluetooth and the app’s Bluetooth permission.").to_owned()}
                            else if l.pick("zh","en")=="zh"{format!("扫描到 {} 台蓝牙设备，其中 {} 台未广播名称。未发现 Microduck 服务标识。请确认机器人已启动，并断开其他手机对它的蓝牙连接后重试。",report.devices,report.unnamed)}
                            else{format!("Found {} BLE devices ({} unnamed). None advertised the Microduck service. Check that the robot has booted, disconnect other Bluetooth clients and retry.",report.devices,report.unnamed)};
                            view!{<p role="status">{message}</p>}.into_any()}else{
                            report.robots.into_iter().map(|robot|{
                                let wifi_name=robot.name.clone();
                                let address=robot.address;
                                let label=address.clone().unwrap_or_else(||if robot.needs_wifi{locale.get().pick("尚未接入 Wi-Fi，请先配网","Join Wi-Fi first")}else{locale.get().pick("未广播 IP，可查询 Wi-Fi 状态","IP unavailable — check Wi-Fi status")}.into());
                                view!{<div class="nearby-device"><div><strong>{robot.name}</strong><small>{label}</small></div><button type="button" class="secondary" disabled={let missing=address.is_none();move||missing||busy.get()} on:click=move |_|{
                                    if let Some(ip)=address.clone(){
                                        set_host.set(ip.clone());set_port.set("8443".into());set_error.set(None);set_note.set(None);set_busy.set(true);
                                        connect_robot(ConnectRequest::Lan{host:ip,port:Some(8443)},set_session,set_busy,set_error,set_policies,set_skills);
                                    }
                                }>{locale.get().pick("连接这台","Connect")}</button></div>
                                <WifiSetup name=wifi_name locale=locale on_address=Callback::new(move |(name,ip):(String,String)|{
                                    nearby.update(|report|{if let Some(robot)=report.as_mut().and_then(|r|r.robots.iter_mut().find(|r|r.name==name)){robot.address=Some(ip);robot.needs_wifi=false;}});
                                })/>}
                            }).collect_view().into_any()
                        })}
                        </div>
                    })}
                    <details class="manual-connect" prop:open=move ||session.get().is_some()><summary>{move||locale.get().pick("手动连接","Connect manually")}</summary>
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

                    </details>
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

            <div class="card trail-card">
                <div class="card-head">
                    <h2>{move || copy.get().trajectory}</h2>
                    <button
                        type="button"
                        class="ghost"
                        on:click=move |_| set_trajectory.set(Vec::new())
                    >
                        {move || copy.get().clear}
                    </button>
                </div>
                {move || {
                    let points = trajectory.get();
                    match points.last() {
                        None => view! {
                            <p class="note">{move || copy.get().trajectory_waiting}</p>
                        }.into_any(),
                        Some(last) => {
                            let (polyline, now) = plot(&points);
                            let text = copy.get();
                            view! {
                                <div class="trail">
                                    <svg
                                        class="trail-map"
                                        viewBox="0 0 100 100"
                                        role="img"
                                        aria-label=text.trajectory
                                    >
                                        <polyline
                                            points=polyline
                                            fill="none"
                                            stroke="currentColor"
                                            stroke-width="1.4"
                                            stroke-linejoin="round"
                                        ></polyline>
                                        {now.map(|(x, y)| view! {
                                            <circle
                                                cx=format!("{x:.2}")
                                                cy=format!("{y:.2}")
                                                r="2"
                                                class="trail-now"
                                            ></circle>
                                        })}
                                    </svg>
                                    <p class="trail-meta">
                                        {format!(
                                            "{} {} · x {:.2} m · y {:.2} m",
                                            points.len(),
                                            text.samples,
                                            last[0],
                                            last[1],
                                        )}
                                    </p>
                                </div>
                            }.into_any()
                        }
                    }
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

                <form class="skill-form" on:submit=save_custom_skill>
                    <h3>{move || copy.get().custom_skill}</h3>
                    <div class="fields">
                        <label class="field">
                            <span>{move || copy.get().skill_name}</span>
                            <input
                                type="text"
                                prop:value=move || skill_name.get()
                                on:input=move |event| set_skill_name.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field field-port">
                            <span>{move || copy.get().skill_duration}</span>
                            <input
                                type="number"
                                min="0"
                                step="0.1"
                                prop:value=move || skill_duration.get()
                                on:input=move |event| set_skill_duration.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().skill_path}</span>
                            <input
                                type="text"
                                prop:value=move || skill_path.get()
                                on:input=move |event| set_skill_path.set(event_target_value(&event))
                            />
                        </label>
                        <label class="field">
                            <span>{move || copy.get().skill_command}</span>
                            <input
                                type="text"
                                prop:value=move || skill_command.get()
                                placeholder=move || copy.get().skill_command_hint
                                on:input=move |event| set_skill_command.set(event_target_value(&event))
                            />
                        </label>
                    </div>
                    <div class="form-actions">
                        <button
                            type="submit"
                            class="secondary"
                            disabled=move || session.get().is_none()
                        >
                            {move || copy.get().save_skill}
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || session.get().is_none()
                            on:click=remove_custom_skill
                        >
                            {move || copy.get().remove_skill}
                        </button>
                    </div>
                </form>
            </div>
        </section>
    }
}

#[component]
fn WifiSetup(
    name: String,
    locale: ReadSignal<Locale>,
    on_address: Callback<(String, String)>,
) -> impl IntoView {
    let robot = StoredValue::new(name);
    let open = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let ssid = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let pin = RwSignal::new(String::new());
    let setup = RwSignal::new(String::new());
    let message = RwSignal::new(String::new());
    let scan_pending = RwSignal::new(false);
    let networks = RwSignal::new(Vec::<String>::new());
    let run = move |action: &'static str| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        scan_pending.set(action == "scan");
        message.set(
            locale
                .get()
                .pick(
                    "正在通过蓝牙请求机器人…",
                    "Contacting robot over Bluetooth…",
                )
                .into(),
        );
        let args = crate::api::WifiArgs {
            name: robot.get_value(),
            action,
            ssid: ssid.get_untracked(),
            password: if action == "join" {
                password.get_untracked()
            } else {
                String::new()
            },
            pin: pin.get_untracked(),
            setup: if action == "authorize" {
                setup.get_untracked()
            } else {
                String::new()
            },
        };
        spawn_local(async move {
            match crate::api::robot_wifi(args).await {
                Ok(report) => {
                    if action == "scan" {
                        message.set(format!("{} Wi-Fi", report.networks.len()));
                        networks.set(report.networks);
                    } else {
                        message.set(
                            [report.state, report.ssid, report.ip4.clone()]
                                .into_iter()
                                .flatten()
                                .collect::<Vec<_>>()
                                .join(" · "),
                        );
                    }
                    if action == "join" {
                        password.set(String::new());
                    }
                    if action == "authorize" {
                        setup.set(String::new());
                    }
                    if let Some(ip) = report.ip4 {
                        busy.set(false);
                        on_address.run((robot.get_value(), ip));
                        return;
                    }
                }
                Err(e) => message.set(e.coded()),
            }
            scan_pending.set(false);
            busy.set(false);
        });
    };
    view! {
        <div class="wifi-setup"><button type="button" class="secondary" on:click=move |_|open.update(|v| *v = !*v)>{move||locale.get().pick("配置 Wi-Fi","Set up Wi-Fi")}</button>
        <Show when=move||open.get()><fieldset disabled=move||busy.get()>
            <button type="button" class="secondary" on:click=move |_|run("status")>{move||locale.get().pick("查看网络状态","Check network status")}</button>
            <button type="button" class="secondary" on:click=move |_|run("scan")>{move||if scan_pending.get(){locale.get().pick("正在扫描网络…","Scanning networks…")}else{locale.get().pick("扫描网络","Scan networks")}}</button>
            <p role="status" aria-live="polite" class="wifi-feedback">{move||message.get()}</p>
            <select aria-label="Wi-Fi" on:change=move|e|ssid.set(event_target_value(&e))><option value="">{move||locale.get().pick("选择网络","Select a network")}</option>{move||networks.get().into_iter().map(|name|view!{<option value=name.clone()>{name.clone()}</option>}).collect_view()}</select>
            <label class="field">"SSID"<input prop:value=move||ssid.get() on:input=move|e|ssid.set(event_target_value(&e))/></label>
            <label class="field">{move||locale.get().pick("Wi-Fi 密码（开放网络留空）","Wi-Fi password (leave blank for open networks)")}<input type="password" autocomplete="off" prop:value=move||password.get() on:input=move|e|password.set(event_target_value(&e))/></label>
            <details><summary>{move||locale.get().pick("机器人配对凭据","Robot credentials")}</summary>
            <label class="field">"PIN"<input type="password" maxlength="6" autocomplete="off" on:input=move|e|pin.set(event_target_value(&e))/></label>
            <label class="field">{move||locale.get().pick("标签设置码","Label setup code")}<input type="password" autocomplete="off" prop:value=move||setup.get() on:input=move|e|setup.set(event_target_value(&e))/></label>
            <button class="secondary" type="button" disabled=move||setup.get().is_empty() on:click=move |_|run("authorize")>{move||locale.get().pick("保存设置码","Save setup code")}</button></details>
            <button type="button" class="primary" disabled=move||ssid.get().is_empty() on:click=move |_|run("join")>{move||locale.get().pick("加入网络","Join network")}</button>
        </fieldset></Show></div>
    }
}
