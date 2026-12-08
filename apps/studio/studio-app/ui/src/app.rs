//! The shell: a framed rail on the left and the selected panel on the right.
//!
//! Each panel is a real view over typed Tauri commands; this file owns only the
//! layout, the language/theme switches and the local profile. No protocol
//! strings and no runtime paths belong here.

use leptos::prelude::*;
use leptos::task::spawn_local;
use studio_core::Locale;

use crate::api::{self, RobotStateView, SessionFacts};
use crate::connect::ConnectPanel;
use crate::copy::catalog;
use crate::deployment::DeploymentPanel;
use crate::models::ModelsPanel;
use crate::panel::Panel;
use crate::product::ProductSelect;
use crate::simulate::SimulatePanel;
use crate::theme::Theme;
use crate::train::TrainPanel;

pub(crate) fn panel_icon(panel: Panel) -> impl IntoView {
    match panel {
        Panel::Train => view! {
            <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M12 3.5 13.7 9l5.5 1.7-5.5 1.7L12 18l-1.7-5.6L4.8 10.7 10.3 9Z" />
                <path d="M18.5 3v4M16.5 5h4M6 18v3M4.5 19.5h3" />
            </svg>
        }
        .into_any(),
        Panel::Models => view! {
            <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="m12 3 9 4.5-9 4.5-9-4.5Z" />
                <path d="m3 12 9 4.5 9-4.5" />
                <path d="m3 16.5 9 4.5 9-4.5" />
            </svg>
        }
        .into_any(),
        Panel::Simulate => view! {
            <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M8 5.5v13l10.5-6.5Z" />
            </svg>
        }
        .into_any(),
        Panel::Deploy => view! {
            <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="M12 16V4" />
                <path d="m7.5 8.5 4.5-4.5 4.5 4.5" />
                <path d="M4 15v3.5A1.5 1.5 0 0 0 5.5 20h13a1.5 1.5 0 0 0 1.5-1.5V15" />
            </svg>
        }
        .into_any(),
        Panel::Connect => ().into_any(),
    }
}

#[component]
pub fn App() -> impl IntoView {
    let (thumbnail, set_thumbnail) = signal(None::<String>);
    spawn_local(async move {
        if let Ok(image) = api::product_thumbnail().await {
            set_thumbnail.set(image);
        }
    });
    let (entered, set_entered) = signal(false);
    let handoff = RwSignal::new(None::<api::ModelRecord>);
    provide_context(handoff);
    let (panel, set_panel) = signal(Panel::Simulate);
    let (connect_open, set_connect_open) = signal(false);
    let (locale, set_locale) = signal(Locale::default());
    let (theme, set_theme) = signal(Theme::default());
    let (session, set_session) = signal(Option::<SessionFacts>::None);
    let (robot_state, set_robot_state) = signal(Option::<RobotStateView>::None);
    let (profile, set_profile) = signal(api::Profile::default());
    let (account_open, set_account_open) = signal(false);
    let (name_edit, set_name_edit) = signal(String::new());

    spawn_local(async move {
        if let Ok(current) = api::session().await {
            set_session.set(current);
        }
    });
    spawn_local(async move {
        if let Ok(loaded) = api::profile_get().await {
            set_name_edit.set(loaded.name.clone());
            set_profile.set(loaded);
        }
    });
    spawn_local(async move {
        let listener = crate::tauri::listen::<RobotStateView, _>("robot-state", move |snapshot| {
            set_robot_state.set(Some(snapshot));
        });
        if let Err(error) = listener.await {
            leptos::logging::debug_warn!("robot-state listener unavailable: {}", error.message);
        }
    });

    let switch_language = move |_| {
        set_locale.update(|current| {
            *current = match *current {
                Locale::Zh => Locale::En,
                Locale::En => Locale::Zh,
            };
        });
    };
    let switch_theme = move |_| set_theme.update(|current| *current = current.toggle());
    let save_profile = move |_| {
        let name = name_edit.get();
        spawn_local(async move {
            match api::profile_save(name).await {
                Ok(saved) => {
                    set_profile.set(saved);
                    set_account_open.set(false);
                }
                Err(failure) => {
                    leptos::logging::debug_warn!("profile save failed: {}", failure.coded());
                }
            }
        });
    };

    view! {
        <div class="studio" class:dark=move || theme.get() == Theme::Dark>
            {move || if !entered.get() {
                view! {
                    <ProductSelect
                        locale=locale
                        set_locale=set_locale
                        theme=theme
                        set_theme=set_theme
                        set_entered=set_entered
                    />
                }.into_any()
            } else {
                let text = catalog(locale.get());
                view! {
                    <div class="frame">
                        <aside class="rail">
                            <div class="rail-head" attr:data-tauri-drag-region="">
                                <button
                                    type="button"
                                    class="rail-back"
                                    aria-label=text.products.back
                                    on:click=move |_| set_entered.set(false)
                                >
                                    <svg viewBox="0 0 24 24" aria-hidden="true">
                                        <path d="M19 12H5" />
                                        <path d="m11 18-6-6 6-6" />
                                    </svg>
                                </button>
                                <span class="rail-mark" aria-hidden="true">
                                    <svg viewBox="0 0 24 24">
                                        <circle class="rail-mark-head" cx="13" cy="10" r="6.4" />
                                        <path class="rail-mark-beak" d="M19 9.4 23 11l-4 1.6Z" />
                                        <circle class="rail-mark-eye" cx="15.2" cy="8.6" r="1.1" />
                                        <path class="rail-mark-tail" d="M5 12.5 1.8 10l1.6 5Z" />
                                    </svg>
                                </span>
                                <span class="rail-name">{move || catalog(locale.get()).product}</span>
                            </div>

                            <button
                                type="button"
                                class="rail-product"
                                aria-label=move || {
                                    let text = catalog(locale.get()).products;
                                    format!("{} — {}", text.name, text.open)
                                }
                                on:click=move |_| set_entered.set(false)
                            >
                                <span class="rail-product-art" aria-hidden="true">
                                    <svg viewBox="0 0 120 120">
                                        <defs>
                                            <linearGradient id="rail-body" x1="0" y1="0" x2="0" y2="1">
                                                <stop offset="0" stop-color="#FFC21A" />
                                                <stop offset="1" stop-color="#E9A700" />
                                            </linearGradient>
                                            <linearGradient id="rail-scene" x1="0" y1="0" x2="1" y2="1">
                                                <stop offset="0" stop-color="#262834" />
                                                <stop offset="1" stop-color="#0D0E12" />
                                            </linearGradient>
                                        </defs>
                                        <rect width="120" height="120" fill="url(#rail-scene)" />
                                        <path d="M0 96 120 48v72H0Z" fill="#1A1C25" opacity=".8" />
                                        <ellipse cx="60" cy="101" rx="26" ry="5" fill="#08090C" opacity=".7" />
                                        <rect x="40" y="84" width="9" height="18" rx="4.5" fill="#E9A700" />
                                        <rect x="71" y="84" width="9" height="18" rx="4.5" fill="#E9A700" />
                                        <rect x="36" y="98" width="17" height="7" rx="3.5" fill="#F7A21E" />
                                        <rect x="67" y="98" width="17" height="7" rx="3.5" fill="#F7A21E" />
                                        <rect x="42" y="63" width="36" height="27" rx="10" fill="url(#rail-body)" />
                                        <rect x="46" y="76" width="28" height="14" rx="7" fill="#2B2D33" />
                                        <circle cx="52" cy="82" r="4.5" fill="#17181C" />
                                        <circle cx="68" cy="82" r="4.5" fill="#17181C" />
                                        <rect x="53" y="54" width="14" height="13" rx="4" fill="#23252B" />
                                        <path d="M40 34c0-11 9-20 20-20s20 9 20 20v10c0 7-5 12-12 12H52c-7 0-12-5-12-12Z" fill="url(#rail-body)" />
                                        <rect x="47" y="32" width="26" height="19" rx="6" fill="#15161A" />
                                        <circle cx="60" cy="41" r="5.5" fill="#2C2E35" stroke="#0C0D10" stroke-width="2" />
                                        <circle cx="60" cy="40" r="1.6" fill="#B9BEC7" />
                                        <rect x="56" y="14" width="8" height="6" rx="3" fill="#2B2D33" />
                                    </svg>
                                    {move || thumbnail.get().map(|src| view! { <img src=src alt="" /> })}
                                </span>
                                <span class="rail-product-name">
                                    {move || catalog(locale.get()).products.name}
                                </span>
                            </button>

                            <nav class="rail-nav" aria-label=move || catalog(locale.get()).navigation>
                                {move || {
                                    let text = catalog(locale.get());
                                    Panel::ALL
                                        .into_iter()
                                        .map(|item| {
                                            let item_text = text.panels[item.index()];
                                            let is_active = move || panel.get() == item;
                                            view! {
                                                <button
                                                    type="button"
                                                    class="rail-item"
                                                    class:active=is_active
                                                    aria-current=move || if panel.get() == item { "page" } else { "false" }
                                                    on:click=move |_| set_panel.set(item)
                                                >
                                                    <span class="rail-icon">{panel_icon(item)}</span>
                                                    <span class="rail-label">{item_text.name}</span>
                                                </button>
                                            }
                                        })
                                        .collect_view()
                                }}
                            </nav>

                            <div class="rail-foot">
                                <button
                                    type="button"
                                    class="rail-user"
                                    aria-expanded=move || account_open.get().to_string()
                                    on:click=move |_| set_account_open.update(|open| *open = !*open)
                                >
                                    <span class="rail-avatar" aria-hidden="true">
                                        {move || {
                                            let text = catalog(locale.get());
                                            profile
                                                .get()
                                                .name
                                                .chars()
                                                .next()
                                                .map(|character| character.to_uppercase().to_string())
                                                .unwrap_or_else(|| text.account.guest.chars().next().unwrap_or('?').to_string())
                                        }}
                                    </span>
                                    <span class="rail-status">
                                        {move || {
                                            let text = catalog(locale.get());
                                            if session.get().is_some() { text.connect.connected } else { text.connect.not_connected }
                                        }}
                                    </span>
                                </button>
                                <span class="rail-signal" aria-hidden="true">
                                    <svg viewBox="0 0 24 24">
                                        <circle cx="9.5" cy="9.5" r="3.6" />
                                        <path d="M9.5 2.6v1.6M9.5 14.8v1.6M2.6 9.5h1.6M14.8 9.5h1.6M4.6 4.6l1.1 1.1M13.3 13.3l1.1 1.1M14.4 4.6l-1.1 1.1" />
                                        <path d="M15 15.5a3.5 3.5 0 0 1 5 3.1v.9h-6v-.9c0-1 .3-1.9.8-2.6Z" />
                                    </svg>
                                </span>
                            </div>
                        </aside>

                        <main class="stage">
                            {move || match panel.get() {
                                Panel::Connect => view! {
                                    <ConnectPanel
                                        session=session
                                        set_session=set_session
                                        robot_state=robot_state
                                        set_robot_state=set_robot_state
                                        locale=locale
                                    />
                                }.into_any(),
                                Panel::Simulate => view! {
                                    <SimulatePanel locale=locale set_panel=set_panel />
                                }.into_any(),
                                Panel::Train => view! {
                                    <TrainPanel locale=locale />
                                }.into_any(),
                                Panel::Models => view! {
                                    <ModelsPanel locale=locale set_panel=set_panel />
                                }.into_any(),
                                Panel::Deploy => view! {
                                    <DeploymentPanel session=session locale=locale set_panel=set_panel open_connect=set_connect_open />
                                }.into_any(),
                            }}
                        </main>
                    </div>
                }.into_any()
            }}

            {move || account_open.get().then(|| {
                let text = catalog(locale.get()).account;
                view! {
                    <div class="modal-backdrop" on:click=move |_| set_account_open.set(false)>
                        <div
                            class="modal-panel account-modal"
                            role="dialog"
                            aria-modal="true"
                            on:click=move |event: leptos::ev::MouseEvent| event.stop_propagation()
                        >
                            <button
                                type="button"
                                class="modal-close"
                                aria-label=move || catalog(locale.get()).close
                                on:click=move |_| set_account_open.set(false)
                            >
                                "×"
                            </button>
                            <h2>{text.profile}</h2>
                            <label class="field">
                                <span>{text.name}</span>
                                <input
                                    type="text"
                                    prop:value=move || name_edit.get()
                                    on:input=move |event| set_name_edit.set(event_target_value(&event))
                                />
                            </label>
                            <button type="button" class="primary" on:click=save_profile>
                                {text.save}
                            </button>
                            <div class="account-actions">
                                <button
                                    type="button"
                                    class="chip"
                                    aria-label=move || catalog(locale.get()).language
                                    on:click=switch_language
                                >
                                    {move || match locale.get() {
                                        Locale::Zh => "EN",
                                        Locale::En => "中文",
                                    }}
                                </button>
                                <button
                                    type="button"
                                    class="chip"
                                    aria-label=move || catalog(locale.get()).theme
                                    on:click=switch_theme
                                >
                                    <span class="chip-dot" aria-hidden="true"></span>
                                    {move || {
                                        let text = catalog(locale.get());
                                        match theme.get() {
                                            Theme::Light => text.light,
                                            Theme::Dark => text.dark,
                                        }
                                    }}
                                </button>
                                <button
                                    type="button"
                                    class="chip"
                                    on:click=move |_| {
                                        set_account_open.set(false);
                                        set_connect_open.set(true);
                                    }
                                >
                                    {move || catalog(locale.get()).connect.connect}
                                </button>
                            </div>
                            <p class="note">{text.local_only}</p>
                        </div>
                    </div>
                }
            })}

            {move || connect_open.get().then(|| view! {
                <div class="modal-backdrop" on:click=move |_| set_connect_open.set(false)>
                    <div
                        class="modal-panel"
                        role="dialog"
                        aria-modal="true"
                        on:click=move |event: leptos::ev::MouseEvent| event.stop_propagation()
                    >
                        <button
                            type="button"
                            class="modal-close"
                            aria-label=move || catalog(locale.get()).close
                            on:click=move |_| set_connect_open.set(false)
                        >
                            "×"
                        </button>
                        <ConnectPanel
                            session=session
                            set_session=set_session
                            robot_state=robot_state
                            set_robot_state=set_robot_state
                            locale=locale
                        />
                    </div>
                </div>
            })}
        </div>
    }
}
