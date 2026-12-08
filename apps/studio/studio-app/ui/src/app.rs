//! The shell: a topbar, a five-item sidebar and the selected panel.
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
use crate::deploy::DeployPanel;
use crate::models::ModelsPanel;
use crate::panel::Panel;
use crate::product::ProductSelect;
use crate::simulate::SimulatePanel;
use crate::theme::Theme;
use crate::train::TrainPanel;

#[component]
pub fn App() -> impl IntoView {
    let (entered, set_entered) = signal(false);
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
                view! {
            <header class="topbar" attr:data-tauri-drag-region="">
                <div class="brand">
                    <span class="brand-mark" aria-hidden="true">"M"</span>
                    <span class="brand-copy">
                        <span class="brand-name">{move || catalog(locale.get()).product}</span>
                        <span class="brand-tag">{move || catalog(locale.get()).tagline}</span>
                    </span>
                </div>

                <div class="topbar-actions">
                    <button type="button" class="chip" on:click=move |_| set_entered.set(false)>
                        <span aria-hidden="true">"←"</span>
                        {move || catalog(locale.get()).products.back}
                    </button>
                    <div class="account">
                        <button
                            type="button"
                            class="chip account-button"
                            aria-expanded=move || account_open.get().to_string()
                            on:click=move |_| set_account_open.update(|open| *open = !*open)
                        >
                            <span class="account-initial" aria-hidden="true">
                                {move || {
                                    let text = catalog(locale.get());
                                    let profile = profile.get();
                                    profile
                                        .name
                                        .chars()
                                        .next()
                                        .map(|character| character.to_uppercase().to_string())
                                        .unwrap_or_else(|| text.account.guest.chars().next().unwrap_or('?').to_string())
                                }}
                            </span>
                            <span>
                                {move || {
                                    let text = catalog(locale.get());
                                    let name = profile.get().name;
                                    if name.is_empty() { text.account.guest.to_owned() } else { name }
                                }}
                            </span>
                        </button>
                        {move || account_open.get().then(|| {
                            let text = catalog(locale.get()).account;
                            view! {
                                <div class="account-menu" role="dialog" aria-label=text.profile>
                                    <p class="account-title">{text.profile}</p>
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
                                    <p class="note">{text.local_only}</p>
                                </div>
                            }
                        })}
                    </div>
                    <button
                        type="button"
                        class="badge badge-button"
                        class:online=move || session.get().is_some()
                        aria-haspopup="dialog"
                        on:click=move |_| set_connect_open.update(|open| *open = !*open)
                    >
                        {move || {
                            let text = catalog(locale.get()).connect;
                            if session.get().is_some() {
                                text.connected
                            } else {
                                text.not_connected
                            }
                        }}
                    </button>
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
                </div>
            </header>

            <div class="shell">
                <nav class="sidebar" aria-label=move || catalog(locale.get()).navigation>
                    <div class="nav-list">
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
                                            class="nav-item"
                                            class:active=is_active
                                            aria-current=move || if panel.get() == item { "page" } else { "false" }
                                            on:click=move |_| set_panel.set(item)
                                        >
                                            <span class="nav-index">{item.number()}</span>
                                            <span class="nav-label">{item_text.name}</span>
                                        </button>
                                    }
                                })
                                .collect_view()
                        }}
                    </div>
                    <p class="sidebar-foot">{move || catalog(locale.get()).footer}</p>
                </nav>

                <main class="content">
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
                            <SimulatePanel
                                session=session
                                set_session=set_session
                                locale=locale
                                set_panel=set_panel
                            />
                        }.into_any(),
                        Panel::Train => view! {
                            <TrainPanel locale=locale />
                        }.into_any(),
                        Panel::Models => view! {
                            <ModelsPanel locale=locale />
                        }.into_any(),
                        Panel::Deploy => view! {
                            <DeployPanel session=session locale=locale />
                        }.into_any(),
                    }}
                </main>
            </div>
                }.into_any()
            }}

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
