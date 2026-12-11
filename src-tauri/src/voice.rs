use serde::Serialize;
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct VoiceEvent {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub level: f32,
}

#[cfg(target_os = "macos")]
mod platform {
    use super::VoiceEvent;
    use std::{
        ffi::{c_char, c_void, CStr, CString},
        sync::Mutex,
    };
    use tauri::{AppHandle, Emitter};

    type VoiceEventCallback = extern "C" fn(
        kind: *const c_char,
        text: *const c_char,
        level: f32,
        user_data: *mut c_void,
    );

    extern "C" {
        fn agy_voice_start(locale_id: *const c_char, cb: VoiceEventCallback, user_data: *mut c_void);
        fn agy_voice_stop();
        fn agy_voice_cancel();
    }

    static ACTIVE_APP: Mutex<Option<AppHandle>> = Mutex::new(None);

    extern "C" fn on_voice_event(
        kind: *const c_char,
        text: *const c_char,
        level: f32,
        _user_data: *mut c_void,
    ) {
        if kind.is_null() {
            return;
        }
        let kind = unsafe { CStr::from_ptr(kind) }
            .to_string_lossy()
            .into_owned();
        let text = if text.is_null() {
            None
        } else {
            Some(
                unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let app = ACTIVE_APP
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        if let Some(app) = app {
            let _ = app.emit(
                "agentdance://voice",
                VoiceEvent { kind, text, level },
            );
        }
    }

    pub fn start(app: AppHandle, locale: Option<String>) -> Result<(), String> {
        {
            let mut guard = ACTIVE_APP
                .lock()
                .map_err(|_| "voice state lock poisoned".to_owned())?;
            *guard = Some(app);
        }
        let c_locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| CString::new(s).ok());
        let ptr = c_locale
            .as_ref()
            .map_or(std::ptr::null(), |s| s.as_ptr());
        unsafe {
            agy_voice_start(ptr, on_voice_event, std::ptr::null_mut());
        }
        Ok(())
    }

    pub fn stop() {
        unsafe {
            agy_voice_stop();
        }
    }

    pub fn cancel() {
        unsafe {
            agy_voice_cancel();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::VoiceEvent;
    use tauri::{AppHandle, Emitter};

    pub fn start(app: AppHandle, _locale: Option<String>) -> Result<(), String> {
        let _ = app.emit(
            "agentdance://voice",
            VoiceEvent {
                kind: "error".into(),
                text: Some("unsupported_platform".into()),
                level: 0.0,
            },
        );
        Err("Voice input is currently supported on macOS only".into())
    }

    pub fn stop() {}
    pub fn cancel() {}
}

pub(crate) fn start_voice_input(app: AppHandle, locale: Option<String>) -> Result<(), String> {
    platform::start(app, locale)
}

pub(crate) fn stop_voice_input() {
    platform::stop();
}

pub(crate) fn cancel_voice_input() {
    platform::cancel();
}
