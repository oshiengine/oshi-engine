mod activities;
pub mod auth;
mod avatars;
mod calendar;
mod character;
mod chat;
mod contacts;
mod events;
mod life_events;
mod logs;
mod media;
mod modules;
mod novel;
mod people;
mod signup;
mod system;
mod travel;
pub mod updates;
mod week;

use axum::extract::DefaultBodyLimit;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use oshi_core::Error;
use serde_json::Value;

use crate::{ApiResult, ApiState, ui};

/// Serializes a handler's answer.
pub(crate) fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(Error::from)?))
}

pub fn all() -> Router<ApiState> {
    Router::new()
        // system
        .route("/health", get(system::health))
        .route("/v1/status", get(system::status))
        .route("/v1/time", get(system::time))
        .route("/v1/i18n/{locale}", get(system::i18n))
        .route(
            "/v1/settings",
            get(system::get_settings).put(system::put_settings),
        )
        .route("/v1/settings/locked", get(system::locked_settings))
        .route("/v1/settings/schema", get(system::settings_schema_route))
        .route("/v1/queue", get(system::queue))
        .route("/v1/ui", get(ui::info))
        .route("/v1/ui/{module}/extensions", get(ui::extensions))
        .route("/v1/ui/{module}/ext/{ext}/{*path}", get(ui::extension_file))
        // logins and sessions
        .route("/v1/auth/login", post(auth::login))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v1/auth/me", get(auth::me))
        .route("/v1/auth/password", post(auth::change_password))
        .route("/v1/auth/setup", get(auth::setup_status).post(auth::setup))
        .route("/v1/auth/signup", get(signup::status).post(signup::signup))
        .route(
            "/v1/auth/invites",
            get(signup::list_invites).post(signup::create_invite),
        )
        .route("/v1/auth/invites/{id}", delete(signup::delete_invite))
        .route("/v1/logins", get(auth::list).post(auth::create))
        .route("/v1/logins/{id}", patch(auth::patch).delete(auth::remove))
        .route("/v1/models/profiles", get(system::model_profiles))
        .route("/v1/models/check", get(system::model_check))
        .route("/v1/watcher/incidents", get(system::incidents))
        .route("/v1/logs/messages", get(logs::messages))
        .route("/v1/debug", get(logs::status).put(logs::switch))
        .route("/v1/debug/entries", get(logs::entries).delete(logs::clear))
        .route("/v1/debug/entries/{id}", get(logs::entry))
        // conversation
        .route("/v1/messages", post(chat::inbound))
        .route("/v1/chats", get(chat::list_chats))
        .route("/v1/chats/{id}", delete(chat::delete_chat))
        .route("/v1/chats/{id}/messages", get(chat::chat_messages))
        .route("/v1/tools", get(chat::list_tools))
        .route("/v1/commands", get(chat::list_commands))
        .route("/v1/tools/results", post(chat::tool_result))
        .route("/v1/events", get(events::stream))
        // files; the size limit is media.max_upload_mb, checked per request
        .route(
            "/v1/media",
            post(media::upload).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/media/{id}", get(media::download))
        // modules talking to the engine
        .route("/v1/modules/hello", post(modules::hello))
        .route("/v1/modules/self/settings", get(modules::self_settings))
        .route("/v1/modules/self/health", post(modules::self_health))
        .route("/v1/modules/self/presence", post(modules::self_presence))
        // users and keys
        .route(
            "/v1/users",
            get(people::list_users).post(people::create_user),
        )
        .route(
            "/v1/users/{id}",
            get(people::get_user)
                .patch(people::update_user)
                .delete(people::delete_user),
        )
        .route("/v1/users/{id}/identities", post(people::link_identity))
        .route("/v1/users/{id}/link-codes", post(people::create_link_code))
        .route(
            "/v1/users/{id}/identities/{platform}/{external}",
            delete(people::unlink_identity),
        )
        .route("/v1/users/{id}/features", get(people::features))
        .route(
            "/v1/users/{id}/features/{feature}",
            put(people::set_feature),
        )
        .route(
            "/v1/users/{id}/relationship",
            get(people::relationship).patch(people::patch_relationship),
        )
        .route(
            "/v1/users/{id}/profile",
            get(people::get_profile).put(people::put_profile),
        )
        .route("/v1/contacts", get(contacts::list).post(contacts::create))
        .route("/v1/contacts/lookup", get(contacts::lookup))
        .route(
            "/v1/contacts/{id}",
            get(contacts::get_one)
                .patch(contacts::update)
                .delete(contacts::remove),
        )
        .route(
            "/v1/contacts/{id}/notes",
            get(contacts::get_notes).put(contacts::put_notes),
        )
        .route(
            "/v1/contacts/{id}/memories",
            get(contacts::memories).post(contacts::link_memory),
        )
        .route(
            "/v1/contacts/{id}/memories/{memory}",
            delete(contacts::unlink_memory),
        )
        .route("/v1/keys", get(people::list_keys).post(people::create_key))
        .route("/v1/keys/{id}", delete(people::revoke_key))
        .route("/v1/scopes", get(people::scopes))
        // character
        .route(
            "/v1/character/personality",
            get(character::get_personality).put(character::put_personality),
        )
        .route(
            "/v1/character/profile",
            get(character::get_profile).put(character::put_profile),
        )
        .route("/v1/character/emotion", get(character::emotion))
        .route("/v1/character/life", get(character::life))
        .route("/v1/character/presence", get(character::presence))
        .route(
            "/v1/character/week",
            get(week::get_week)
                .put(week::put_week)
                .delete(week::reset_week),
        )
        .route("/v1/character/week/blocks", post(week::add_block))
        .route(
            "/v1/character/week/blocks/{id}",
            put(week::put_block).delete(week::delete_block),
        )
        .route(
            "/v1/character/week/preview",
            get(week::preview).post(week::preview_draft),
        )
        .route("/v1/character/presets", get(week::presets))
        .route(
            "/v1/activities",
            get(activities::list).post(activities::create),
        )
        .route("/v1/activities/history", get(activities::history))
        .route(
            "/v1/activities/{id}",
            get(activities::get_one)
                .patch(activities::change)
                .delete(activities::cancel),
        )
        .route(
            "/v1/character/events",
            get(life_events::list).post(life_events::plan),
        )
        .route(
            "/v1/character/events/{id}",
            get(life_events::get_one)
                .patch(life_events::change)
                .delete(life_events::delete),
        )
        .route(
            "/v1/character/album",
            get(media::album).merge(post(media::album_add).layer(DefaultBodyLimit::disable())),
        )
        .route(
            "/v1/character/album/{id}",
            patch(media::album_patch).delete(media::album_remove),
        )
        .route(
            "/v1/memory/short",
            get(character::get_short).put(character::put_short),
        )
        .route("/v1/memory", get(character::list_memories))
        .route("/v1/memory/recall", get(character::recall))
        .route("/v1/memory/{id}", delete(character::forget))
        .route("/v1/stances", get(character::stances))
        .route("/v1/stances/{id}", delete(character::delete_stance))
        // novel mode
        .route("/v1/calendars", get(calendar::list).post(calendar::add))
        .route("/v1/calendars/events", get(calendar::events))
        .route(
            "/v1/calendars/{id}",
            get(calendar::get)
                .patch(calendar::patch)
                .delete(calendar::remove),
        )
        .route("/v1/calendars/{id}/sync", post(calendar::sync))
        .route(
            "/v1/calendar/feeds",
            get(calendar::feeds).post(calendar::create_feed),
        )
        .route("/v1/calendar/feeds/{id}", delete(calendar::delete_feed))
        .route("/v1/calendar/her/{file}", get(calendar::her_ics))
        .route("/v1/scenes", get(novel::list).post(novel::create))
        .route(
            "/v1/scenes/{id}",
            get(novel::get_one).put(novel::update).delete(novel::remove),
        )
        // places and travel times
        .route("/v1/places", get(travel::list).post(travel::create))
        .route(
            "/v1/places/{id}",
            get(travel::get_one)
                .put(travel::update)
                .delete(travel::remove),
        )
        .route("/v1/travel", get(travel::usage))
        .route("/v1/travel/geocode", get(travel::geocode))
        .route("/v1/travel/route", post(travel::route))
        .route("/v1/novel/state", get(novel::state))
        .route("/v1/novel/move", post(novel::move_to))
        .route("/v1/novel/touch", post(novel::touch))
        .route("/v1/novel/background/{token}", get(novel::background))
        // Avatars; the upload limit is avatar.max_model_mb, checked per request
        .route(
            "/v1/avatars",
            get(avatars::list).merge(post(avatars::upload).layer(DefaultBodyLimit::disable())),
        )
        .route("/v1/avatars/active", get(avatars::active))
        .route("/v1/avatars/runtimes", get(avatars::runtimes))
        .route(
            "/v1/avatars/runtimes/cubism-core",
            get(avatars::core_status)
                .delete(avatars::core_delete)
                .merge(put(avatars::core_put).layer(DefaultBodyLimit::disable())),
        )
        .route(
            "/v1/avatars/runtimes/cubism-core/fetch",
            post(avatars::core_fetch),
        )
        .route(
            "/v1/avatars/runtimes/spine/fetch",
            post(avatars::spine_fetch),
        )
        .route(
            "/v1/avatars/runtimes/spine/{version}",
            delete(avatars::spine_delete)
                .merge(put(avatars::spine_put).layer(DefaultBodyLimit::disable())),
        )
        .route(
            "/v1/avatars/runtimes/cubism2",
            get(avatars::cubism2_status)
                .delete(avatars::cubism2_delete)
                .merge(put(avatars::cubism2_put).layer(DefaultBodyLimit::disable())),
        )
        .route("/v1/avatars/runtimes/{file}", get(avatars::runtime_js))
        .route("/v1/avatars/files/{token}/{*path}", get(avatars::file))
        .route(
            "/v1/avatars/{id}",
            get(avatars::get_one)
                .patch(avatars::patch)
                .delete(avatars::remove),
        )
        .route("/v1/avatars/{id}/rig", put(avatars::rig))
        .route("/v1/avatars/{id}/view", get(avatars::view))
        // The Live2D routes of before 0.16, kept for older clients.
        .route(
            "/v1/live2d/models",
            get(avatars::list_live2d)
                .merge(post(avatars::upload).layer(DefaultBodyLimit::disable())),
        )
        .route(
            "/v1/live2d/models/{id}",
            get(avatars::get_one)
                .patch(avatars::patch)
                .delete(avatars::remove),
        )
        .route("/v1/live2d/active", get(avatars::active_live2d))
        .route("/v1/live2d/files/{token}/{*path}", get(avatars::file))
        .route(
            "/v1/live2d/core",
            get(avatars::core_status)
                .delete(avatars::core_delete)
                .merge(put(avatars::core_put).layer(DefaultBodyLimit::disable())),
        )
        .route("/v1/live2d/core/fetch", post(avatars::core_fetch))
        .route("/v1/live2d/core.js", get(avatars::core_js))
        // module management and store
        .route("/v1/modules", get(modules::list))
        .route("/v1/store", get(modules::store))
        .route("/v1/modules/install", post(modules::install))
        .route("/v1/modules/{id}", delete(modules::remove))
        .route("/v1/modules/{id}/enable", post(modules::enable))
        .route("/v1/modules/{id}/disable", post(modules::disable))
        .route("/v1/modules/{id}/update", post(modules::update))
        .route("/v1/modules/{id}/rollback", post(modules::rollback))
        .route(
            "/v1/modules/{id}/settings",
            get(modules::get_settings).put(modules::put_settings),
        )
        .route("/v1/modules/{id}/schema", get(modules::schema))
        // engine updates
        .route("/v1/updates", get(updates::check))
        .route("/v1/updates/apply", post(updates::apply))
        .route("/v1/updates/backups", get(updates::backups))
}
