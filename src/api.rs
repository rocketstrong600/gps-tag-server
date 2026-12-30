pub mod boxes;
pub mod comms;
pub mod dev;
#[allow(clippy::too_many_arguments)] // the client half of `admin_create_timed_effect`
pub mod effects;
pub mod games;
pub mod hand;
pub mod ledger;
pub mod map;
pub mod packs;
pub mod play;
pub mod review;
pub mod spectator;
pub mod submissions;

pub use flow::api::{auth, teams};

#[cfg(feature = "ssr")]
pub fn app_state() -> Result<crate::server::state::AppState, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>().ok_or_else(|| ServerFnError::new("AppState missing from context"))
}

#[cfg(feature = "ssr")]
pub fn db() -> Result<sqlx::SqlitePool, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.flow.pool)
        .ok_or_else(|| ServerFnError::new("AppState missing from context"))
}

#[cfg(feature = "ssr")]
pub fn srv_cfg() -> Result<crate::server::config::ServerConfig, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.server_config)
        .ok_or_else(|| ServerFnError::new("ServerConfig missing from context"))
}

#[cfg(feature = "ssr")]
pub fn events() -> Result<crate::server::events::EventBus, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.flow.events)
        .ok_or_else(|| ServerFnError::new("EventBus missing from context"))
}

#[cfg(feature = "ssr")]
pub fn boxes() -> Result<crate::server::mqtt::BoxManager, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.boxes)
        .ok_or_else(|| ServerFnError::new("BoxManager missing from context"))
}

#[cfg(feature = "ssr")]
pub fn comms() -> Result<crate::server::comms::CommsQueue, leptos::prelude::ServerFnError> {
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.comms)
        .ok_or_else(|| ServerFnError::new("CommsQueue missing from context"))
}

#[cfg(feature = "ssr")]
pub fn effects_mgr() -> Result<crate::server::effects::EffectsManager, leptos::prelude::ServerFnError>
{
    use crate::server::state::AppState;
    use leptos::prelude::{use_context, ServerFnError};

    use_context::<AppState>()
        .map(|state| state.effects)
        .ok_or_else(|| ServerFnError::new("EffectsManager missing from context"))
}
