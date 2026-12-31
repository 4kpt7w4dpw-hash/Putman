//! Domain models: requests, collections, variable scopes.
//! Inspired by postman-collection / product-docs scopes (reports/04).

#![allow(unused_imports)] // re-exports form public module surface

pub mod agent_init;
pub mod agent_tools;
pub mod ai;
pub mod assertions;
pub mod assets;
pub mod auth_extra;
pub mod auth_fields;
pub mod capture_proxy;
pub mod captures;
pub mod cli_runner;
pub mod cloud_sync;
pub mod codegen;
pub mod collection;
pub mod console;
pub mod cookies;
pub mod diagnose;
pub mod curl_import;
pub mod digest;
pub mod doc_gen;
pub mod dynamic_vars;
pub mod env_diff;
pub mod environment;
pub mod governance;
pub mod graphql_schema;
pub mod insights;
pub mod history;
pub mod changelog;
pub mod impex;
pub mod import_formats;
pub mod collection_lint;
pub mod integrations;
pub mod interceptor;
pub mod items;
pub mod kafka;
pub mod live;
pub mod proto;
pub mod terminal;
pub mod table;
pub mod json_lint;
pub mod jwt;
pub mod openapi;
pub mod openapi_watch;
pub mod json_query;
pub mod mock_server;
pub mod mcp_policy;
pub mod mcp_server;
pub mod mcp_setup;
pub mod markdown;
pub mod net_settings;
pub mod oauth;
pub mod perf_runner;
pub mod pkcs12_util;
pub mod protocols;
pub mod public_apis;
pub mod request;
pub mod response_diff;
pub mod run_capture;
pub mod sandbox;
pub mod schedule;
pub mod scripts;
pub mod settings;
pub mod shortcuts;
pub mod sync_server;
pub mod sync_team;
pub mod telemetry;
pub mod tree_undo;
pub mod variables;
pub mod vault;
pub mod vscode_theme;
pub mod whats_new;
pub mod updater;

pub use auth_extra::base64_encode;
pub use assertions::{
    assertions_to_script, infer_json_schema, merge_assertions, suggest_from_response,
    suggest_schema_from_body, Assertion, AssertionKind,
};
pub use assets::{
    copy_file_to_assets, ensure_assets_dir, resolve_asset_path, DEFAULT_ASSETS_DIR,
};
pub use captures::{apply_captures, extract_capture, upsert_capture, Capture, CaptureSource};
pub use capture_proxy::CaptureProxyHandle;
pub use codegen::{generate_snippet_resolved, snippet_languages};
pub use collection::{
    find_example_across, normalize_tag, update_example_across, COLLECTION_STATUSES,
    add_folder_under, add_request_under, ancestor_ids_for_request, ancestor_ids_for_tree_node,
    batch_duplicate_across,
    batch_move_items, collapsed_except_expanded, collapsible_tree_ids, collect_all_subtree_ids,
    delete_needs_confirmation, demo_collections, duplicate_across, filter_tree_rows,
    generate_crud_folder,
    find_request_across, flatten_collections, flatten_collections_filtered,
    flatten_collections_searchable, folder_child_count, is_internal_mcp_test_collection,
    folder_path_to_request, insert_item_under, is_draft_dirty, item_contains_id, move_item_to, paste_target_parent_id,
    remint_pasted_item, request_path_names, request_tab_display_name, resolve_ancestor_auth, snapshot_tree_item,
    purge_from_trash, remove_across, rename_across, reorder_before, favorites_first, restore_from_trash,
    save_request_to_collections, search_highlight_term, sort_collections_by,
    sort_items_by, sort_parent_node_by, trash_collection, valid_move_destinations,
    AncestorAuthOrigin, Collection, CollectionItem, CollectionSortMode, Folder, MoveDestination,
    ParsedTreeQuery, RunnerPreset, SearchKindFilter, TreeRow, TreeRowKind,
};
pub use changelog::{Change, ChangelogEntry};
pub use console::{push_console, ConsoleLevel, ConsoleLine, NetRecord, CONSOLE_MAX};
pub use cookies::{Cookie, CookieJar};
pub use digest::{build_digest_authorization, digest_uri, DigestChallenge};
pub use doc_gen::{generate_static_doc_html, generate_swagger_ui_html};
pub use env_diff::{
    compare_environments, export_diff_markdown, sync_all_missing_to_target, sync_var_to_target,
    DiffStatus, EnvDiffReport, VarDiffRow,
};
pub use environment::{
    deduplicate_environments_by_id, demo_environments, ensure_default_environments,
    export_environment_json, find_environment, import_environment_json,
    reorder_environments, upsert_environments, EnvVar, Environment, DEFAULT_ENV_NAMES,
};
pub use collection_lint::{lint_collections, lint_error_count, LintIssue, LintSeverity};
pub use tree_undo::TreeUndo;
pub use history::{previous_call, push_history, HistoryEntry, HISTORY_MAX};
pub use openapi_watch::{collection_spec_drift, mark_collection_spec_synced, spec_mtime_secs};
pub use impex::{
    bundled_postman_collections, export_collection_v21, export_openapi3, export_request_item,
    export_har_entry, import_collection_v21, import_curl, import_har, import_openapi3,
    import_request_item,
    upsert_collection, ImpexError, UpsertCollectionResult,
};
pub use json_lint::{beautify_json_body, format_json_body, lint_json_body};
pub use json_query::{query_json, root_keys, scalar_or_compact_json};
pub use impex::reconcile_openapi3_collection;
pub use import_formats::{import_auto_bundle, import_bruno_dir, ImportBundle};
pub use mock_server::{
    routes_from_collections, save_example_to_request, start_mock, start_mock_with_options,
    MockFaultConfig, MockHandle, MockRoute,
};
pub use oauth::{fetch_oauth2_token, OAuthError};
pub use perf_runner::PerfReport;
pub use protocols::{
    graphql_ws_subscribe, graphql_ws_subscribe_with_headers, grpc_unary_target,
    grpc_unary_with_headers, mcp_call_tool, mcp_list_tools, GrpcTarget,
    mqtt_publish_opts, mqtt_subscribe_once, socketio_session, split_mcp_args, sse_listen,
    sse_stream_with_options, sse_stream_with_progress, ws_connect_session,
    ws_connect_session_with_headers, McpToolInfo, MqttActionResult, SseEvent,
    SseStreamEvent, SseStreamProgress, SseStreamResult, WsSession,
    WsSessionEvent,
};
pub use request::{
    build_url_with_params, carry_descriptions, extract_path_param_keys, extract_url_query_params,
    substitute_path_params, sync_path_params, AuthConfig, AuthExtra, AuthType, BodyMode,
    FormDataField, HttpMethod, KeyValue, OAuth2Config, OAuth2Grant, RawLanguage, RequestDraft, RequestProtocol,
    compact_response_for_disk, ResponseView, SavedExample, TestResult, TimingBreakdown,
    WsPreset, APP_USER_AGENT,
};
pub use response_diff::{diff_bodies, normalize_body_for_diff, DiffLine, DiffStats};
pub use sandbox::{
    apply_request_header_removals, apply_request_header_upserts, body_mode_label, run_js_sandbox_ex,
    SandboxExecution, SandboxExtras, SandboxOutcome, SandboxResponse,
};
pub use schedule::{DataFormat, Frequency, RunSettings, Schedule, DAY_NAMES};
pub use scripts::{normalize_script_to_pm, run_script_ex, ScriptRunOutcome};
pub use cloud_sync::{
    collection_without_secrets, 
    abort_git_rebase, branch_name_for_env, clone_or_ensure, default_branch, detect_git_conflicts,
    get_conflict_file_versions, get_team_activity, get_team_activity_ex,
    import_workspace_globals, import_workspace_tree, is_git_repo, is_merge_in_progress,
    is_noreply_user, is_rebase_in_progress, link_folder, load_synced_tree_with_secrets,
    merge_collection_secrets, merge_global_secrets, merge_secret_values,
    normalize_remote_for_compare, open_in_file_manager, pull_workspace, push_workspace,
    read_origin_url, refresh_status, remote_storage_dir_name, resolve_git_conflicts,
    status_summary, switch_env_branch, switch_git_workspace, sync_environment, sync_on_save,
    ChangedFile, CommitDiffLine, CommitDiffLineKind, CommitFileDiff, SyncResult, SyncedWorkspace,
    TeamActivity, TeamCommit, TeamMember,
};
pub use settings::{
    default_zoom_percent, AccentIntensity, AppSettings, ClientCertSettings, CloudSyncSettings,
    CornerRadius, DefaultResponseTab, MethodColors, MonoFontFamily, ProxyMode, ProxySettings,
    RecentGitRepo, RequestSettings, ThemeGroup, ThemeSelection, UiDensity, UiFontFamily,
    UiSettings, UiTheme, WorkbenchLayout,
};
pub use vscode_theme::{parse_vscode_theme_file, parse_vscode_theme_str, CustomTheme};
pub use variables::{
    apply_collection_map, apply_collection_var_edit, apply_env_var_edit, apply_environment_map,
    apply_var_insert, iter_var_spans, replace_var_token,
    render_var_highlight_html, snap_to_char_boundary,
    var_insert_context, variables_in_request, VarHoverInfo, VarResolveScope, VarSpan, VariableContext, VariableScope,
    VariableSuggestion,
};
#[cfg(test)]
pub use variables::{find_var_at, utf16_offset_to_byte_offset};
pub use vault::{resolve_vault_key, VaultStore, VAULT_ACCOUNT_ID};
pub use updater::{
    check_for_updates, current_app_bundle, download_and_verify_update_with_progress,
    install_update_and_restart, is_newer_version, open_browser_url, platform_asset_name,
    random_update_check_delay, reveal_or_open_installer, verify_sha256_manifest, UpdateInfo,
    UpdateProgress, UpdateStage, CURRENT_VERSION,
};
pub use diagnose::{
    apply_diagnosis_fix, diagnose_response, DiagnosisFix, DiagnosisFixAction, DiagnosisReport,
};
pub use graphql_schema::{
    build_operation_snippet, fetch_introspection_schema, parse_introspection_json, GraphqlField,
    GraphqlSchema, GraphqlType,
};
pub use whats_new::{
    fetch_github_release_notes, release_notes, should_open_whats_new, ReleaseEntry,
    ReleaseSection, RemoteReleaseNote,
};

/// PATH as the person's shell sets it. An app started from the Finder only gets the short system one,
/// where programs such as npx are missing.
pub(crate) fn user_path() -> &'static str {
    static PATH: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let own = std::env::var("PATH").unwrap_or_default();
        if !cfg!(unix) {
            return own;
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        // The mark skips what a profile prints by itself.
        let out = background_command(shell).args(["-lc", "printf 'PUTMAN_PATH=%s\\n' \"$PATH\""]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let found = text.lines().find_map(|l| l.strip_prefix("PUTMAN_PATH=")).unwrap_or_default().to_string();
        if found.is_empty() { own } else { found }
    });
    &PATH
}

/// Create a `Command` that suppresses transient console windows on Windows GUI builds.
pub(crate) fn background_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
