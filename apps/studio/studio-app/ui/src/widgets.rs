//! Small view helpers shared by the live panels.

use leptos::prelude::*;

/// A two-column fact list, the shell's shape for labeled values.
pub fn facts(fields: Vec<(impl Into<String>, String)>) -> impl IntoView {
    view! {
        <dl class="session-facts">
            {fields
                .into_iter()
                .map(|(label, value)| {
                    let label: String = label.into();
                    view! {
                        <div>
                            <dt>{label}</dt>
                            <dd>{value}</dd>
                        </div>
                    }
                })
                .collect_view()}
        </dl>
    }
}
