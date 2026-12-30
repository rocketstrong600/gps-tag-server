//! How the site words and shows a failure.

use leptos::{prelude::*, reactive::signal::MappedSignal};

/// A server function's refusal as the server worded it, or plain words for a
/// request that never reached it.
pub fn error_text(error: &ServerFnError) -> String {
    match error {
        ServerFnError::ServerError(message) => message.clone(),
        ServerFnError::Request(_) => "Couldn't reach the server. Check your connection.".into(),
        other => other.to_string(),
    }
}

/// A failure in words, read out by screen readers when it appears.
pub fn alert(text: impl Into<String>) -> AnyView {
    view! { <p class="alert-error" role="alert">{text.into()}</p> }.into_any()
}

/// Why a read failed.
pub fn error_note(error: &ServerFnError) -> AnyView {
    alert(error_text(error))
}

/// Why an action's last run failed, until a later one works.
pub fn failure<T: Send + Sync + 'static>(
    result: MappedSignal<Option<Result<T, ServerFnError>>>,
) -> impl Fn() -> Option<AnyView> + Copy + Send + 'static {
    move || result.with(|r| r.as_ref().and_then(|r| r.as_ref().err()).map(error_note))
}
