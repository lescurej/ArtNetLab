mod artnet;
mod commands;
mod discovery;
mod rdm;
mod settings;
mod state;
mod wav;

use state::AppState;
use tauri::{Emitter, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .setup(|app| {
            let cfg = settings::read_settings(app.handle());
            let state: tauri::State<AppState> = app.state();
            state.set_receiver_config(cfg.receiver);
            state.set_sender_config(cfg.sender);
            state.set_discovery_interval_sec(cfg.discovery_interval_sec);
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = app_handle.state::<AppState>();
                if let Err(e) = commands::start_receiver(app_handle.clone(), state).await {
                    eprintln!("receiver autostart failed: {e}");
                    let _ = app_handle.emit("receiver:fault", e);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_receiver_config,
            commands::set_receiver_config,
            commands::start_receiver,
            commands::stop_receiver,
            commands::get_sender_config,
            commands::set_sender_config,
            commands::start_sender,
            commands::stop_sender,
            commands::set_channels_and_push,
            commands::set_master,
            commands::send_dmx_values,
            commands::save_settings,
            commands::load_settings,
            commands::stop_playback,
            commands::set_event_filter,
            commands::write_text_file,
            commands::read_text_file,
            commands::read_binary_file,
            commands::patch_animation_params,
            commands::start_animation,
            commands::stop_animation,
            commands::save_wav_recording,
            commands::load_wav_recording,
            commands::play_file,
            commands::play_wav_file,
            commands::artnet_discover,
            commands::rdm_scan,
            commands::rdm_set_dmx_address,
            commands::rdm_identify
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
