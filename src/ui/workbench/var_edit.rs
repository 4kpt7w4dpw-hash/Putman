//! Writes a variable where it lives: environment, collection, globals, vault or request path.

use dioxus::prelude::*;
use uuid::Uuid;

use super::state::{sync_env_vars, WorkbenchState};
use crate::core::{apply_collection_var_edit, apply_env_var_edit, sync_path_params, KeyValue, VarResolveScope};
use crate::ui::var_hover::VarEditEvent;

pub fn apply(mut st: WorkbenchState, evt: VarEditEvent) {
    let (name, scope, value, added) = match evt {
        VarEditEvent::Save { name, scope, value, .. } => (name, scope, value, false),
        VarEditEvent::Create { name, scope, value } => (name, scope, value, true),
    };
    let to = match scope {
        VarResolveScope::Path => {
            set_path_param(st, &name, value);
            "the request path"
        }
        VarResolveScope::Environment if set_in_environment(st, &name, &value) => "the environment",
        VarResolveScope::Collection if set_in_collection(st, &name, &value) => "the collection",
        VarResolveScope::Global | VarResolveScope::Vault | VarResolveScope::Local => {
            st.vars.with_mut(|v| v.apply_edit(scope, &name, &value));
            match scope {
                VarResolveScope::Vault => "the vault",
                VarResolveScope::Local => "the local variables",
                _ => "globals",
            }
        }
        VarResolveScope::Unresolved | VarResolveScope::Dynamic => return,
        // No environment or collection is active.
        _ => {
            st.vars.with_mut(|v| v.apply_edit(VarResolveScope::Global, &name, &value));
            "globals"
        }
    };
    st.persist();
    st.status_msg.set(if added { format!("added {name} to {to}") } else { format!("updated {name}") });
}

fn set_path_param(mut st: WorkbenchState, name: &str, value: String) {
    let mut d = st.draft.peek().clone();
    d.path_params = sync_path_params(&d.url, &d.path_params);
    match d.path_params.iter_mut().find(|p| p.key == name) {
        Some(p) => p.value = value.clone(),
        None => d.path_params.push(KeyValue::new(name, &value)),
    }
    if st.open_tabs.peek().iter().any(|t| t.id == d.id) {
        st.open_tabs.with_mut(|tabs| {
            if let Some(slot) = tabs.iter_mut().find(|t| t.id == d.id) {
                *slot = d.clone();
            }
        });
    }
    st.draft.set(d);
    st.vars.with_mut(|v| v.path.insert(name.to_string(), value));
}

fn set_in_environment(st: WorkbenchState, name: &str, value: &str) -> bool {
    let Some(id) = *st.active_env_id.peek() else { return false };
    edit_environment(st, id, |env| apply_env_var_edit(env, name, value))
}

/// Collection of the open request, or the active one.
pub fn target_collection(st: WorkbenchState) -> Option<Uuid> {
    let request = st.draft.peek().id;
    let cols = st.collections.peek();
    let owner = cols.iter().find(|c| c.find_request(request).is_some()).map(|c| c.id);
    let active = *st.active_collection_id.peek();
    owner.or_else(|| active.filter(|id| cols.iter().any(|c| c.id == *id)))
}

fn set_in_collection(mut st: WorkbenchState, name: &str, value: &str) -> bool {
    let Some(id) = target_collection(st) else { return false };
    let vars = st.collections.with_mut(|cols| {
        let col = cols.iter_mut().find(|c| c.id == id)?;
        apply_collection_var_edit(col, name, value);
        Some(col.variables_map())
    });
    let Some(vars) = vars else { return false };
    if *st.active_collection_id.peek() == Some(id) {
        st.vars.with_mut(|v| v.collection = vars);
    }
    true
}

/// Changes one environment and the values requests use when it is the active one.
pub fn edit_environment(mut st: WorkbenchState, id: Uuid, edit: impl FnOnce(&mut crate::core::Environment)) -> bool {
    let found = st.environments.with_mut(|envs| envs.iter_mut().find(|e| e.id == id).map(edit).is_some());
    if found && *st.active_env_id.peek() == Some(id) {
        let envs = st.environments.peek().clone();
        st.vars.with_mut(|v| sync_env_vars(&envs, Some(id), v));
    }
    found
}

/// Adds an empty environment and returns its id.
pub fn new_environment(mut st: WorkbenchState) -> Uuid {
    let env = st.environments.with_mut(|envs| {
        let name = (1..)
            .map(|n| if n == 1 { "New Environment".to_string() } else { format!("New Environment {n}") })
            .find(|n| envs.iter().all(|e| e.name != *n))
            .unwrap_or_default();
        let env = crate::core::Environment::new(name);
        let id = env.id;
        envs.push(env);
        id
    });
    st.persist();
    env
}

pub fn delete_environment(mut st: WorkbenchState, id: Uuid) {
    st.close_page(id);
    st.environments.with_mut(|envs| envs.retain(|e| e.id != id));
    // Never fall through to another environment: the next request would go somewhere unexpected.
    if *st.active_env_id.peek() == Some(id) {
        super::cloud::switch_to_env(st, None);
    }
    if *st.editing_env_id.peek() == Some(id) {
        st.editing_env_id.set(None);
    }
    st.persist();
}
