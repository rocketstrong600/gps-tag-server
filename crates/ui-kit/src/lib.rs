//! The pieces every page is built from: buttons, dialogs, drawers, forms, and
//! how a failure reads. They know nothing of games. `docs/UI_KIT.md` lists them.
use leptos::prelude::*;

mod buttons;
mod drawer;
mod errors;
mod photo;
mod unsaved;

pub use buttons::{Confirm, Switch};
pub use drawer::{Side, SideDrawer};
pub use errors::{alert, error_note, error_text, failure};
pub use photo::Photo;
pub use unsaved::{Edit, SaveButton, Unsaved};

/// "1 hold", "3 holds".
pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `false` on the server and while the page hydrates, then `true`. Anything
/// that depends on data the server may have rendered differently (an
/// attribute such as `hidden`) should wait for it: hydration keeps the
/// server's attributes, so a value the browser computes differently from the
/// start would never be applied.
pub fn hydrated() -> Signal<bool> {
    let mounted = RwSignal::new(false);
    Effect::new(move |_| mounted.set(true));
    mounted.into()
}

/// Renders `children` only in the browser, once the page has hydrated, and
/// `fallback` until then. For views that read a `LocalResource`: one never
/// resolves on the server, so reading it there would make the nearest
/// `Suspense` fall back over the whole page.
///
/// Also for a view that makes its own `Resource` inside a `Suspense`, when it's
/// hidden until the page hydrates anyway. The server renders those children
/// more than once and drops the first copy, whose reads can then fail with
/// "missing from context". The browser starts from that first copy, so it
/// panics as it hydrates and the page stops responding. A view that must
/// render on the server makes its reads outside instead, as `LiveGames` does.
#[component]
pub fn ClientOnly(#[prop(optional, into)] fallback: ViewFn, children: ChildrenFn) -> impl IntoView {
    let mounted = hydrated();
    move || match mounted.get() {
        true => children().into_any(),
        false => fallback.run(),
    }
}
