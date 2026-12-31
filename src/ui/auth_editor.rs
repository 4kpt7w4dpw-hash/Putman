//! Authorization tab of a request, folder or collection.

use dioxus::prelude::*;

use super::code_editor::{EditorSyntax, MultilineCodeField};
use super::icons::ActionIcon;
use super::var_hover::{VarEditEvent, VarHoverInput};
use super::{SelectMenu, SelectOption};
use crate::core::auth_fields::{self, AuthField, FieldKind};
use crate::core::oauth::{fetch_oauth2_token, is_token_expired, refresh_oauth2_token};
use crate::core::request::SavedToken;
use crate::core::{AncestorAuthOrigin, AuthConfig, AuthType, OAuth2Config, OAuth2Grant, VariableContext};

fn summary(auth_type: AuthType) -> &'static str {
    match auth_type {
        AuthType::Inherit => "The request uses the authorization of the folder or collection it is in.",
        AuthType::NoAuth => "This request does not use any authorization.",
        AuthType::Digest => "The request is sent once, then again with an answer to the server's challenge.",
        AuthType::Ntlm => "Only the first NTLM message is sent. Servers that ask for the full exchange will refuse it.",
        AuthType::Jwt => "The token is signed and added when you send the request.",
        AuthType::Asap => "Atlassian S2S token, signed and added when you send the request.",
        _ => "The authorization data is added when you send the request.",
    }
}

#[component]
pub(crate) fn AuthEditor(
    auth: AuthConfig,
    ancestor_origin: Option<AncestorAuthOrigin>,
    #[props(default)] vars: Option<VariableContext>,
    #[props(default)] on_var_edit: Option<EventHandler<VarEditEvent>>,
    on_edit_parent_auth: EventHandler<uuid::Uuid>,
    on_change: EventHandler<AuthConfig>,
) -> Element {
    let mut live_auth = use_signal(|| auth.clone());
    if *live_auth.peek() != auth {
        live_auth.set(auth.clone());
    }
    let mut advanced = use_signal(|| false);
    let vars = vars.unwrap_or_default();
    let auth_type = auth.auth_type;
    let change = use_callback(move |next: AuthConfig| {
        live_auth.set(next.clone());
        on_change.call(next);
    });
    let hs = auth_type == AuthType::Jwt && auth_fields::value(&auth, "algorithm").starts_with("HS");
    let shown: Vec<AuthField> = auth_fields::fields(auth_type)
        .iter()
        .copied()
        .filter(|f| match (auth_type, f.key) {
            (AuthType::Jwt, "secret" | "isSecretBase64Encoded") => hs,
            (AuthType::Jwt, "privateKey") => !hs,
            (AuthType::Jwt, "headerPrefix") => !auth_fields::in_query(&auth),
            (AuthType::Jwt, "queryParamKey") => auth_fields::in_query(&auth),
            _ => true,
        })
        .collect();
    let chevron = if advanced() { "chevron-down" } else { "chevron-right" };
    let has_advanced = shown.iter().any(|f| f.advanced);
    let render = |f: AuthField| {
        rsx! {
            AuthFieldRow { key: "{auth_type:?}-{f.key}", field: f, auth: live_auth, vars: vars.clone(), on_var_edit, on_change: change }
        }
    };
    rsx! {
        div { class: "auth-layout",
            div { class: "auth-side",
                span { class: "auth-type-field-label", "Auth Type" }
                div { class: "auth-type-select-wrap",
                    SelectMenu {
                        class: "auth-type-select".to_string(),
                        aria_label: "Authorization type".to_string(),
                        value: auth_fields::type_key(auth_type).to_string(),
                        on_change: move |v: String| {
                            let mut a = live_auth.peek().clone();
                            a.auth_type = auth_fields::type_from_key(&v).unwrap_or(AuthType::NoAuth);
                            advanced.set(false);
                            change.call(a);
                        },
                        options: auth_fields::ALL_TYPES
                            .iter()
                            .map(|(t, label)| SelectOption::new(auth_fields::type_key(*t), *label))
                            .collect::<Vec<_>>(),
                    }
                }
                span { class: "auth-type-summary", "{summary(auth_type)}" }
            }
            div { class: "auth-main",
                if auth_type == AuthType::Inherit {
                    InheritedAuth { origin: ancestor_origin, on_edit: on_edit_parent_auth }
                }
                if auth_type == AuthType::Oauth2 {
                    h4 { class: "auth-section", "Current Token" }
                    SavedTokens { auth: live_auth, on_change: change }
                }
                for f in shown.iter().copied().filter(|f| !f.advanced) {
                    {render(f)}
                }
                if auth_type == AuthType::Oauth2 {
                    Oauth2Form { auth: live_auth, vars: vars.clone(), on_var_edit, on_change: change }
                }
                if has_advanced {
                    button {
                        class: "auth-advanced-toggle",
                        r#type: "button",
                        aria_expanded: if advanced() { "true" } else { "false" },
                        onclick: move |_| advanced.toggle(),
                        ActionIcon { name: chevron, size: 14 }
                        "Advanced configuration"
                    }
                    if advanced() {
                        p { class: "hint", "PutMan fills in the fields you leave empty when it sends the request." }
                        for f in shown.iter().copied().filter(|f| f.advanced) {
                            {render(f)}
                        }
                    }
                }
                if shown.iter().any(|f| f.is_secret()) {
                    p { class: "hint", "Keep secrets out of shared collections: store them in the Vault and use " code { "{{{{vault:name}}}}" } "." }
                }
            }
        }
    }
}

#[component]
fn AuthFieldRow(
    field: AuthField,
    auth: Signal<AuthConfig>,
    vars: VariableContext,
    on_var_edit: Option<EventHandler<VarEditEvent>>,
    on_change: Callback<AuthConfig>,
) -> Element {
    let value = auth_fields::get(&auth.read(), field.key);
    let key = field.key;
    let set = move |v: String| {
        let mut a = auth.peek().clone();
        auth_fields::set(&mut a, key, v);
        on_change.call(a);
    };
    rsx! {
        AuthInput {
            id: format!("auth-{key}"),
            label: field.label.to_string(),
            kind: field.kind,
            placeholder: field.placeholder.to_string(),
            value: if matches!(field.kind, FieldKind::Choice(_)) { auth_fields::value(&auth.read(), key) } else { value },
            vars,
            on_var_edit,
            on_input: set,
        }
    }
}

fn option_label(value: &str) -> &str {
    match value {
        "header" => "Request Headers",
        "query" => "Query Params",
        other => other,
    }
}

#[component]
fn AuthInput(
    id: String,
    label: String,
    kind: FieldKind,
    placeholder: String,
    value: String,
    vars: VariableContext,
    on_var_edit: Option<EventHandler<VarEditEvent>>,
    on_input: EventHandler<String>,
) -> Element {
    let mut revealed = use_signal(|| false);
    // A variable name is not a secret: keep it readable.
    let masked = !revealed() && !value.is_empty() && !value.contains("{{");
    let eye = if revealed() { "eye-off" } else { "eye" };
    let wide = matches!(kind, FieldKind::Area | FieldKind::SecretArea);
    let control = match kind {
        FieldKind::Check => rsx! {
            input {
                id: "{id}",
                r#type: "checkbox",
                checked: value == "true",
                onchange: move |evt: Event<FormData>| on_input.call(if evt.checked() { "true".into() } else { String::new() }),
            }
        },
        FieldKind::Choice(options) => rsx! {
            SelectMenu {
                class: "auth-type-select".to_string(),
                aria_label: label.clone(),
                value: value.clone(),
                on_change: move |v: String| on_input.call(v),
                options: options.iter().map(|o| SelectOption::new(*o, option_label(o))).collect::<Vec<_>>(),
            }
        },
        FieldKind::Area => rsx! {
            MultilineCodeField {
                class: "body-editor auth-area".to_string(),
                value: value.clone(),
                placeholder,
                vars: Some(vars),
                on_var_edit,
                syntax: EditorSyntax::Json,
                on_change: move |v: String| on_input.call(v),
            }
        },
        FieldKind::SecretArea => rsx! {
            textarea {
                id: "{id}",
                class: if masked { "auth-area auth-masked" } else { "auth-area" },
                spellcheck: "false",
                placeholder: "{placeholder}",
                value: "{value}",
                oninput: move |evt: Event<FormData>| on_input.call(evt.value()),
            }
        },
        FieldKind::Text | FieldKind::Secret => rsx! {
            div { class: if kind == FieldKind::Secret && masked { "auth-input auth-masked" } else { "auth-input" },
                VarHoverInput {
                    class: "kv-var-input".to_string(),
                    value: value.clone(),
                    placeholder,
                    input_id: id.clone(),
                    vars,
                    on_input: move |v: String| on_input.call(v),
                    on_var_edit: move |evt| {
                        if let Some(h) = on_var_edit {
                            h.call(evt);
                        }
                    },
                }
            }
        },
    };
    rsx! {
        div { class: if wide { "auth-field wide" } else { "auth-field" },
            label { class: "auth-field-label", r#for: "{id}", "{label}" }
            div { class: "auth-control",
                {control}
                if matches!(kind, FieldKind::Secret | FieldKind::SecretArea) && !value.is_empty() && !value.contains("{{") {
                    button {
                        class: "btn-icon auth-reveal",
                        r#type: "button",
                        title: if revealed() { "Hide" } else { "Show" },
                        aria_label: if revealed() { "Hide value" } else { "Show value" },
                        onclick: move |_| revealed.toggle(),
                        ActionIcon { name: eye, size: 14 }
                    }
                }
            }
        }
    }
}

#[component]
fn InheritedAuth(origin: Option<AncestorAuthOrigin>, on_edit: EventHandler<uuid::Uuid>) -> Element {
    let Some(origin) = origin else {
        return rsx! {
            p { class: "hint", "The folders and the collection around this request have no authorization set up." }
        };
    };
    let id = origin.id;
    let kind = if origin.is_collection { "collection" } else { "folder" };
    let auth = &origin.auth;
    let rows: Vec<(&str, String)> = auth_fields::fields(auth.auth_type)
        .iter()
        .filter(|f| !matches!(f.kind, FieldKind::Area | FieldKind::SecretArea | FieldKind::Check))
        .filter_map(|f| {
            let v = auth_fields::get(auth, f.key);
            let shown = if f.is_secret() && !v.contains("{{") { "••••••••".to_string() } else { v.clone() };
            (!v.is_empty()).then_some((f.label, shown))
        })
        .collect();
    rsx! {
        div { class: "auth-inherited-card",
            p {
                "This request uses "
                strong { "{auth_fields::type_label(auth.auth_type)}" }
                " from {kind} "
                button { class: "link-btn", r#type: "button", onclick: move |_| on_edit.call(id), "{origin.name}" }
                "."
            }
            for (label, value) in rows {
                div { key: "{label}", class: "auth-field",
                    span { class: "auth-field-label", "{label}" }
                    span { class: "auth-inherited-value", "{value}" }
                }
            }
        }
    }
}

fn token_name(count: usize) -> String {
    format!("Token {}", count + 1)
}

/// Copies what a token request returned; the rest of the form may have changed meanwhile.
fn take_token(o: &mut OAuth2Config, got: OAuth2Config, name: &str) {
    o.access_token = got.access_token;
    o.expires_at_epoch_s = got.expires_at_epoch_s;
    if !got.refresh_token.is_empty() {
        o.refresh_token = got.refresh_token;
    }
    o.saved_tokens.retain(|t| t.name != name);
    o.saved_tokens.insert(
        0,
        SavedToken {
            name: name.to_string(),
            access_token: o.access_token.clone(),
            refresh_token: o.refresh_token.clone(),
            expires_at_epoch_s: o.expires_at_epoch_s,
        },
    );
}

#[component]
fn SavedTokens(auth: Signal<AuthConfig>, on_change: Callback<AuthConfig>) -> Element {
    let o = auth.read().oauth2.clone();
    let current = o.saved_tokens.iter().position(|t| t.access_token == o.access_token);
    let state = match o.expires_at_epoch_s {
        _ if o.access_token.is_empty() => "Get a token below, or paste one.".to_string(),
        None => "This token has no expiry date.".into(),
        Some(_) if is_token_expired(&o, 0) => "This token has expired.".into(),
        Some(at) => match chrono::DateTime::from_timestamp(at as i64, 0) {
            Some(t) => format!("Expires {}", t.with_timezone(&chrono::Local).format("%b %-d, %-I:%M %p")),
            None => String::new(),
        },
    };
    let expired = is_token_expired(&o, 0);
    rsx! {
        if !o.saved_tokens.is_empty() {
            div { class: "auth-field",
                span { class: "auth-field-label", "Saved token" }
                div { class: "auth-control",
                    SelectMenu {
                        class: "auth-type-select".to_string(),
                        aria_label: "Saved token".to_string(),
                        value: current.map(|i| i.to_string()).unwrap_or_default(),
                        on_change: move |v: String| {
                            let mut a = auth.peek().clone();
                            let Some(t) = v.parse::<usize>().ok().and_then(|i| a.oauth2.saved_tokens.get(i).cloned()) else { return };
                            a.oauth2.access_token = t.access_token;
                            a.oauth2.refresh_token = t.refresh_token;
                            a.oauth2.expires_at_epoch_s = t.expires_at_epoch_s;
                            on_change.call(a);
                        },
                        options: std::iter::once(SelectOption::new("", "Pasted token"))
                            .chain(o.saved_tokens.iter().enumerate().map(|(i, t)| SelectOption::new(i.to_string(), t.name.clone())))
                            .collect::<Vec<_>>(),
                    }
                    if let Some(i) = current {
                        button {
                            class: "btn-icon",
                            r#type: "button",
                            title: "Delete this saved token",
                            aria_label: "Delete this saved token",
                            onclick: move |_| {
                                let mut a = auth.peek().clone();
                                if i < a.oauth2.saved_tokens.len() {
                                    a.oauth2.saved_tokens.remove(i);
                                }
                                a.oauth2.access_token.clear();
                                a.oauth2.refresh_token.clear();
                                a.oauth2.expires_at_epoch_s = None;
                                on_change.call(a);
                            },
                            ActionIcon { name: "delete", size: 14 }
                        }
                    }
                }
            }
        }
        p { class: if expired { "hint auth-expired" } else { "hint" }, "{state}" }
    }
}

#[component]
fn Oauth2Form(
    auth: Signal<AuthConfig>,
    vars: VariableContext,
    on_var_edit: Option<EventHandler<VarEditEvent>>,
    on_change: Callback<AuthConfig>,
) -> Element {
    let mut waiting = use_signal(|| false);
    // Raised by Cancel, so that a late answer is ignored.
    let mut run = use_signal(|| 0u32);
    let mut error = use_signal(|| None::<String>);
    let mut name = use_signal(String::new);
    let o = auth.read().oauth2.clone();
    let grant = auth_fields::get(&auth.read(), "grant_type");
    let code = o.grant == OAuth2Grant::AuthorizationCode;

    let token_vars = vars.clone();
    let ask = use_callback(move |refresh: bool| {
        run += 1;
        let this = run();
        waiting.set(true);
        error.set(None);
        // Variables are filled in for the token server only; the form keeps them.
        let mut filled = auth.peek().clone();
        auth_fields::for_each_text(&mut filled, |s| *s = token_vars.resolve_string(s));
        spawn(async move {
            let done = tokio::task::spawn_blocking(move || {
                let mut o = filled.oauth2;
                if refresh { refresh_oauth2_token(&mut o) } else { fetch_oauth2_token(&mut o) }.map(|_| o)
            })
            .await;
            if run() != this {
                return;
            }
            waiting.set(false);
            match done {
                Ok(Ok(got)) => {
                    let mut a = auth.peek().clone();
                    let known = a.oauth2.saved_tokens.iter().find(|t| refresh && t.access_token == a.oauth2.access_token);
                    let typed = name.peek().trim().to_string();
                    let label = match known {
                        Some(t) => t.name.clone(),
                        None if typed.is_empty() => token_name(a.oauth2.saved_tokens.len()),
                        None => typed,
                    };
                    take_token(&mut a.oauth2, got, &label);
                    on_change.call(a);
                }
                Ok(Err(e)) => error.set(Some(e.to_string())),
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    });

    let fields: Vec<(&str, &str, FieldKind, &str)> = [
        (code, ("redirect_uri", "Callback URL", FieldKind::Text, "http://127.0.0.1:8765/callback")),
        (code, ("authUrl", "Auth URL", FieldKind::Text, "https://example.com/login/oauth/authorize")),
        (o.grant == OAuth2Grant::DeviceCode, ("deviceAuthUrl", "Device Authorization URL", FieldKind::Text, "https://example.com/device/code")),
        (true, ("accessTokenUrl", "Access Token URL", FieldKind::Text, "https://example.com/login/oauth/access_token")),
        (true, ("clientId", "Client ID", FieldKind::Text, "Client ID")),
        (true, ("clientSecret", "Client Secret", FieldKind::Secret, "Client Secret")),
        (true, ("scope", "Scope", FieldKind::Text, "read:org")),
    ]
    .into_iter()
    .filter_map(|(on, f)| on.then_some(f))
    .collect();
    let set = move |key: &'static str, v: String| {
        let mut a = auth.peek().clone();
        auth_fields::set(&mut a, key, v);
        on_change.call(a);
    };
    let can_ask = !o.access_token.is_empty() || !o.token_url.trim().is_empty();
    rsx! {
        h4 { class: "auth-section", "Configure New Token" }
        div { class: "auth-field",
            label { class: "auth-field-label", r#for: "auth-token-name", "Token Name" }
            input {
                id: "auth-token-name",
                r#type: "text",
                placeholder: token_name(o.saved_tokens.len()),
                value: "{name}",
                oninput: move |evt: Event<FormData>| name.set(evt.value()),
            }
        }
        div { class: "auth-field",
            span { class: "auth-field-label", "Grant type" }
            SelectMenu {
                class: "auth-type-select".to_string(),
                aria_label: "Grant type".to_string(),
                value: grant,
                on_change: move |v: String| set("grant_type", v),
                options: vec![
                    SelectOption::new("authorization_code", "Authorization Code"),
                    SelectOption::new("authorization_code_with_pkce", "Authorization Code (With PKCE)"),
                    SelectOption::new("client_credentials", "Client Credentials"),
                    SelectOption::new("device_code", "Device Code"),
                ],
            }
        }
        for (key, label, kind, placeholder) in fields {
            AuthInput {
                key: "{key}",
                id: format!("auth-oauth2-{key}"),
                label: label.to_string(),
                kind,
                placeholder: placeholder.to_string(),
                value: auth_fields::get(&auth.read(), key),
                vars: vars.clone(),
                on_var_edit,
                on_input: move |v: String| set(key, v),
            }
        }
        if waiting() {
            div { class: "auth-waiting", role: "status",
                super::loading::Spinner { class: "spinner-sm".to_string() }
                span { if code { "Finish signing in in your browser…" } else { "Waiting for the token…" } }
                button {
                    class: "btn btn-ghost",
                    r#type: "button",
                    onclick: move |_| {
                        run += 1;
                        waiting.set(false);
                    },
                    "Cancel"
                }
            }
        } else {
            div { class: "auth-actions",
                button {
                    class: "btn btn-primary",
                    r#type: "button",
                    disabled: o.token_url.trim().is_empty(),
                    title: if o.token_url.trim().is_empty() { "Enter the access token URL first" } else { "" },
                    onclick: move |_| ask.call(false),
                    "Get New Access Token"
                }
                if can_ask && !o.refresh_token.is_empty() {
                    button { class: "btn btn-ghost", r#type: "button", onclick: move |_| ask.call(true), "Refresh token" }
                }
            }
        }
        if let Some(e) = error() {
            div { class: "runner-detail-error", role: "alert", "Could not get a token. {e}" }
        }
    }
}
