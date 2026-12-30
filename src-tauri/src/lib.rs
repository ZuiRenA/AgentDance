mod commands;
mod open_with;
mod voice;

use agentdance_core::AgentEngine;
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tokio::sync::broadcast::error::RecvError;

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let engine = Arc::new(AgentEngine::from_env().map_err(std::io::Error::other)?);
            let mut events = engine.subscribe();
            let handle = app.handle().clone();
            app.manage(engine);
            tauri::async_runtime::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => {
                            if let Err(error) = handle.emit("agentdance://event", event) {
                                eprintln!("Failed to emit workflow event: {error}");
                            }
                        }
                        Err(RecvError::Lagged(count)) => {
                            eprintln!("Workflow event listener missed {count} events");
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::check_providers,
            commands::check_usage,
            commands::refresh_provider_models,
            commands::open_external_link,
            commands::reveal_in_folder,
            commands::list_open_with_apps,
            commands::open_file_with_app,
            commands::pick_open_with_app,
            commands::open_provider_cli,
            commands::pick_workspace_directory,
            commands::create_session,
            commands::get_session,
            commands::delete_session,
            commands::rename_session,
            commands::regenerate_session_title,
            commands::update_session_workspace,
            commands::post_board_message,
            commands::cancel_session_run,
            commands::post_sidechat_message,
            commands::cancel_sidechat_run,
            commands::clear_sidechat,
            commands::summarize_sidechat_watch,
            commands::cancel_sidechat_watch,
            commands::search_sessions_rag,
            commands::cancel_session_rag_search,
            commands::steer_session_message,
            commands::promote_pending_steers,
            commands::remove_pending_steer,
            commands::write_clipboard_text,
            commands::read_clipboard_text,
            commands::compact_session,
            commands::get_workspace_changes,
            commands::list_workspace_files,
            commands::read_preview_file,
            commands::read_image_data_url,
            commands::filter_existing_preview_files,
            commands::list_skills,
            commands::get_file_diff,
            commands::save_attachment,
            commands::pick_attachment_files,
            commands::run_pipeline,
            commands::run_board_workflow,
            commands::update_config,
            commands::sync_external_projects,
            commands::start_voice_input,
            commands::stop_voice_input,
            commands::cancel_voice_input,
            commands::toggle_smart_maximize,
        ])
        .run(tauri::generate_context!())
        .expect("running AgentDance desktop");
}
