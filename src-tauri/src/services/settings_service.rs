use tauri::AppHandle;
use tauri_plugin_autostart::ManagerExt;
use crate::models::reminder::Reminder;
use crate::models::settings::AppSettings;
use crate::storage::{settings_repo, reminder_repo};
use chrono::Local;

pub fn get_settings(_app: &AppHandle) -> Result<AppSettings, Box<dyn std::error::Error>> {
    Ok(settings_repo::get_all()?)
}

pub fn update_settings(settings: AppSettings) -> Result<(), Box<dyn std::error::Error>> {
    Ok(settings_repo::update_all(&settings)?)
}

pub fn set_auto_start(app: &AppHandle, enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let autostart_manager = app.autolaunch();
    if enabled {
        autostart_manager.enable()?;
    } else {
        autostart_manager.disable()?;
    }

    if get_auto_start(app)? != enabled {
        return Err("系统启动项未按预期更新，请检查系统启动设置".into());
    }
    // 仅记录上次成功设置的偏好，便于提示系统启动项已失效。
    settings_repo::set("auto_start", &serde_json::to_string(&enabled)?)?;
    Ok(())
}

pub fn get_auto_start(app: &AppHandle) -> Result<bool, Box<dyn std::error::Error>> {
    Ok(app.autolaunch().is_enabled()?)
}

pub fn get_next_reminder(_app: &AppHandle) -> Result<Option<Reminder>, Box<dyn std::error::Error>> {
    let reminders = reminder_repo::get_enabled_reminders()?;
    let current_time = Local::now().format("%H:%M").to_string();

    // 找到下一个要触发的提醒
    let next = reminders.iter()
        .filter(|r| r.remind_time > current_time)
        .min_by_key(|r| &r.remind_time)
        .or_else(|| reminders.first())
        .cloned();

    Ok(next)
}
