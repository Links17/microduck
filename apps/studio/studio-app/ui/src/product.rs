//! The product-selection screen shown before the workbench.
//!
//! The workbench works on one product, so this screen has one card. Selecting
//! it enters the shell; the shell's back chip returns here.

use leptos::prelude::*;
use studio_core::Locale;

use crate::copy::catalog;
use crate::theme::Theme;

#[component]
pub fn ProductSelect(
    locale: ReadSignal<Locale>,
    set_locale: WriteSignal<Locale>,
    theme: ReadSignal<Theme>,
    set_theme: WriteSignal<Theme>,
    set_entered: WriteSignal<bool>,
) -> impl IntoView {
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
        <div class="product-screen">
            <header class="product-top" attr:data-tauri-drag-region="">
                <div class="brand">
                    <span class="brand-mark" aria-hidden="true">"M"</span>
                    <span class="brand-copy">
                        <span class="brand-name">{move || catalog(locale.get()).product}</span>
                        <span class="brand-tag">{move || catalog(locale.get()).tagline}</span>
                    </span>
                </div>
                <div class="topbar-actions">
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

            <main class="product-main">
                <p class="product-eyebrow">{move || catalog(locale.get()).products.choose}</p>
                <h1 class="product-title">{move || catalog(locale.get()).products.choose}</h1>
                <p class="note product-hint">{move || catalog(locale.get()).products.hint}</p>

                <button
                    type="button"
                    class="product-card"
                    aria-label=move || {
                        let text = catalog(locale.get()).products;
                        format!("{} — {}", text.name, text.open)
                    }
                    on:click=move |_| set_entered.set(true)
                >
                    <span class="product-art" aria-hidden="true">
                        <svg viewBox="0 0 96 96" role="img">
                            <path class="duck-tail" d="M22 50 L4 38 L16 64 Z" />
                            <ellipse class="duck-body" cx="46" cy="58" rx="28" ry="20" />
                            <circle class="duck-head" cx="68" cy="34" r="16" />
                            <path class="duck-beak" d="M81 31 L96 36 L81 42 Z" />
                            <circle class="duck-eye" cx="72" cy="30" r="2.2" />
                            <rect class="duck-leg" x="36" y="74" width="6" height="13" rx="3" />
                            <rect class="duck-leg" x="52" y="74" width="6" height="13" rx="3" />
                        </svg>
                    </span>
                    <span class="product-body">
                        <span class="product-name">
                            <strong>{move || catalog(locale.get()).products.name}</strong>
                            <span class="badge">{move || catalog(locale.get()).products.version}</span>
                        </span>
                        <span class="product-blurb">{move || catalog(locale.get()).products.blurb}</span>
                        <span class="product-tags">
                            {move || {
                                catalog(locale.get())
                                    .products
                                    .tags
                                    .into_iter()
                                    .map(|tag| view! { <span class="chip">{tag}</span> })
                                    .collect_view()
                            }}
                        </span>
                    </span>
                    <span class="product-go" aria-hidden="true">"→"</span>
                </button>
            </main>
        </div>
    }
}
