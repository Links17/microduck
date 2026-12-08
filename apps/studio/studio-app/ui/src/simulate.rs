//! The Simulate panel entry point.
//!
//! The policy console lives in [`crate::viewer`]; this module keeps the shell's
//! panel name stable without carrying a second copy of the simulation UI.

use leptos::prelude::*;
use studio_core::Locale;

use crate::panel::Panel;
use crate::viewer::SimViewer;

#[component]
pub fn SimulatePanel(locale: ReadSignal<Locale>, set_panel: WriteSignal<Panel>) -> impl IntoView {
    view! { <SimViewer locale=locale set_panel=set_panel /> }
}
