//! The shell: a topbar, a five-item sidebar and the selected panel.
//!
//! Everything here is static placeholder content. Adding a real action means a
//! typed Tauri command backed by `studio-robot` or `studio-runtime`; no
//! protocol strings belong in this file.

use leptos::prelude::*;
use studio_core::Locale;

use crate::copy::{PanelText, catalog};
use crate::panel::Panel;
use crate::theme::Theme;

#[component]
pub fn App() -> impl IntoView {
    let (panel, set_panel) = signal(Panel::Connect);
    let (locale, set_locale) = signal(Locale::default());
    let (theme, set_theme) = signal(Theme::default());

    let switch_language = move |_| {
        set_locale.update(|current| {
            *current = match *current {
                Locale::Zh => Locale::En,
                Locale::En => Locale::Zh,
            };
        });
    };
    let switch_theme = move |_| set_theme.update(|current| *current = current.toggle());

    view! {
        <div class="studio" class:dark=move || theme.get() == Theme::Dark>
            <header class="topbar">
                <div class="brand">
                    <span class="brand-mark" aria-hidden="true">"M"</span>
                    <span class="brand-copy">
                        <span class="brand-name">{move || catalog(locale.get()).product}</span>
                        <span class="brand-tag">{move || catalog(locale.get()).tagline}</span>
                    </span>
                </div>

                <div class="topbar-actions">
                    <span class="badge">{move || catalog(locale.get()).skeleton}</span>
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
                    {move || view! { <PanelSheet panel=panel.get() locale=locale.get() /> }}
                </main>
            </div>
        </div>
    }
}

#[component]
fn PanelSheet(panel: Panel, locale: Locale) -> impl IntoView {
    let text = catalog(locale);
    let sheet: PanelText = text.panels[panel.index()];

    view! {
        <section class="panel">
            <div class="panel-head">
                <span class="kicker">{panel.number()}</span>
                <h1>{sheet.title}</h1>
                <p class="summary">{sheet.summary}</p>
            </div>

            <div class="facts">
                {sheet
                    .facts
                    .into_iter()
                    .map(|(label, value)| {
                        view! {
                            <div class="fact">
                                <span class="fact-label">{label}</span>
                                <span class="fact-value">{value}</span>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>

            <div class="empty">
                <span class="empty-mark" aria-hidden="true"></span>
                <h2>{sheet.empty_title}</h2>
                <p>{sheet.empty_body}</p>
                <button type="button" class="primary" disabled=true>
                    {sheet.action}
                </button>
                <span class="note">{text.action_note}</span>
            </div>
        </section>
    }
}
