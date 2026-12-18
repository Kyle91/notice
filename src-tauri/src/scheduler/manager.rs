use tauri::{AppHandle, Emitter, Manager};
use tokio::time::Duration;
use tokio::sync::Mutex;
use chrono::{Local, Timelike, Datelike, DateTime, Utc};
use std::collections::HashMap;
use std::sync::Arc;
use once_cell::sync::Lazy;

use crate::storage::{reminder_repo, reminder_log_repo, settings_repo};
use crate::models::reminder::{Reminder, RemindType};
use crate::models::reminder_log::LogAction;
use crate::notification::{serverchan, popup, tray};

/// 延迟提醒项
#[derive(Debug, Clone)]
pub struct SnoozeItem {
    pub reminder_uuid: String,
    pub snooze_until: DateTime<Utc>,
    pub original_triggered_at: DateTime<Utc>,
}

/// 循环提醒项
#[derive(Debug, Clone)]
pub struct LoopItem {
    pub reminder_uuid: String,
    pub next_loop_at: DateTime<Utc>,
    pub original_triggered_at: DateTime<Utc>,
}

/// 全局延迟队列
static SNOOZE_QUEUE: Lazy<Arc<Mutex<HashMap<String, SnoozeItem>>>> =
    Lazy::new(|| Arc::new(Mutex::new(HashMap::new())));

/// 全局循环提醒队列
static LOOP_QUEUE: Lazy<Arc<Mutex<HashMap<String, LoopItem>>>> =
    Lazy::new(|| Arc::new(Mutex::new(HashMap::new())));

/// 全局待超时检测队列（已触发但未完成的提醒）
static TIMEOUT_QUEUE: Lazy<Arc<Mutex<HashMap<String, (DateTime<Utc>, i32)>>>> =
    Lazy::new(|| Arc::new(Mutex::new(HashMap::new())));

/// 添加延迟提醒到队列
pub async fn add_snooze(reminder_uuid: &str, minutes: i32, triggered_at: DateTime<Utc>) {
    let snooze_until = Utc::now() + chrono::Duration::minutes(minutes as i64);
    println!("[调度器] 添加延迟提醒: {} 将在 {} 分钟后 ({}) 触发",
        reminder_uuid, minutes, snooze_until.with_timezone(&chrono::Local).format("%H:%M:%S"));
    let item = SnoozeItem {
        reminder_uuid: reminder_uuid.to_string(),
        snooze_until,
        original_triggered_at: triggered_at,
    };
    let mut queue = SNOOZE_QUEUE.lock().await;
    queue.insert(reminder_uuid.to_string(), item);
    println!("[调度器] 延迟队列当前大小: {}", queue.len());
}

/// 从延迟队列移除
pub async fn remove_snooze(reminder_uuid: &str) {
    let mut queue = SNOOZE_QUEUE.lock().await;
    queue.remove(reminder_uuid);
}

/// 添加循环提醒到队列
pub async fn add_loop(reminder_uuid: &str, interval_minutes: i32, triggered_at: DateTime<Utc>) {
    let next_loop_at = Utc::now() + chrono::Duration::minutes(interval_minutes as i64);
    let item = LoopItem {
        reminder_uuid: reminder_uuid.to_string(),
        next_loop_at,
        original_triggered_at: triggered_at,
    };
    let mut queue = LOOP_QUEUE.lock().await;
    queue.insert(reminder_uuid.to_string(), item);
}

/// 从循环队列移除（完成时调用）
pub async fn remove_loop(reminder_uuid: &str) {
    let mut queue = LOOP_QUEUE.lock().await;
    queue.remove(reminder_uuid);
}

/// 添加超时检测
pub async fn add_timeout_check(reminder_uuid: &str, timeout_minutes: i32) {
    let mut queue = TIMEOUT_QUEUE.lock().await;
    queue.insert(reminder_uuid.to_string(), (Utc::now(), timeout_minutes));
}

/// 从超时队列移除
pub async fn remove_timeout_check(reminder_uuid: &str) {
    let mut queue = TIMEOUT_QUEUE.lock().await;
    queue.remove(reminder_uuid);
}

/// 启动时立即检查。短时休眠后重新读取本地时钟，避免唤醒后逐分钟重放。
pub async fn start_scheduler(app: AppHandle) {
    let mut last_minute = None;
    loop {
        let now = Local::now();
        let minute = now.timestamp().div_euclid(60);
        if last_minute != Some(minute) {
            last_minute = Some(minute);
            check_reminders(&app, now).await;
            check_snooze_queue(&app).await;
            check_loop_queue(&app).await;
            check_timeout_queue(&app).await;
        }
        let seconds = 60 - Local::now().second();
        tokio::time::sleep(Duration::from_secs(seconds.min(5) as u64)).await;
    }
}

async fn check_reminders(app: &AppHandle, now: DateTime<Local>) {
    let reminders = match reminder_repo::get_enabled_reminders() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[调度器] 获取提醒失败: {}", e);
            return;
        }
    };

    for reminder in reminders {
        if is_due_today(&reminder, now) {
            trigger_reminder(app, &reminder).await;
        }
    }
}

fn is_due_today(reminder: &Reminder, now: DateTime<Local>) -> bool {
    let Some(time) = crate::utils::time::parse_time(&reminder.remind_time) else {
        return false;
    };
    if !reminder.is_enabled || reminder.deleted_at.is_some() || time > now.time() {
        return false;
    }

    let today = now.date_naive();
    if let Some(last) = reminder.last_triggered_at {
        if reminder.remind_type == RemindType::Once || last.with_timezone(&Local).date_naive() == today {
            return false;
        }
    }

    // 以分钟为单位。过了计划时间才新建、导入或重新启用的提醒从下次开始。
    let updated = reminder.updated_at.with_timezone(&Local);
    if updated.date_naive() == today && (updated.hour(), updated.minute()) > (time.hour(), time.minute()) {
        return false;
    }

    match reminder.remind_type {
        RemindType::Daily | RemindType::Once => true,
        RemindType::Weekday => reminder.weekdays.as_ref().is_some_and(|days| {
            days.contains(&(today.weekday().number_from_monday() as u8))
        }),
        RemindType::Monthly => reminder.monthdays.as_ref().is_some_and(|days| {
            let last = get_last_day_of_month(today.year(), today.month());
            days.iter().any(|&day| day.min(last) == today.day() as u8)
        }),
    }
}

/// 获取指定年月的最后一天
fn get_last_day_of_month(year: i32, month: u32) -> u8 {
    use chrono::NaiveDate;

    // 获取下个月的第一天，然后减一天
    let next_month = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };

    next_month
        .and_then(|d| d.pred_opt())
        .map(|d| d.day() as u8)
        .unwrap_or(28) // fallback
}

/// 检查延迟队列
async fn check_snooze_queue(app: &AppHandle) {
    let now = Utc::now();
    let mut to_trigger = vec![];

    {
        let queue = SNOOZE_QUEUE.lock().await;
        if !queue.is_empty() {
            println!("[调度器] 延迟队列中有 {} 个项目", queue.len());
            for (uuid, item) in queue.iter() {
                let remaining = item.snooze_until.signed_duration_since(now);
                println!("[调度器]   - {} 还剩 {} 秒", uuid, remaining.num_seconds());
            }
        }
    }

    {
        let mut queue = SNOOZE_QUEUE.lock().await;
        let expired: Vec<String> = queue.iter()
            .filter(|(_, item)| item.snooze_until <= now)
            .map(|(k, _)| k.clone())
            .collect();

        for uuid in expired {
            if let Some(item) = queue.remove(&uuid) {
                println!("[调度器] 延迟提醒到期: {}", uuid);
                to_trigger.push(item);
            }
        }
    }

    for item in to_trigger {
        if let Ok(Some(reminder)) = reminder_repo::get_by_uuid(&item.reminder_uuid) {
            if reminder.is_enabled {
                println!("[调度器] 触发延迟提醒: {}", reminder.title);
                trigger_reminder_internal(app, &reminder, true).await;
            } else {
                println!("[调度器] 延迟提醒已禁用，跳过: {}", reminder.title);
            }
        } else {
            println!("[调度器] 延迟提醒未找到: {}", item.reminder_uuid);
        }
    }
}

/// 检查循环队列
async fn check_loop_queue(app: &AppHandle) {
    let now = Utc::now();
    let mut to_trigger = vec![];

    {
        let mut queue = LOOP_QUEUE.lock().await;
        let expired: Vec<String> = queue.iter()
            .filter(|(_, item)| item.next_loop_at <= now)
            .map(|(k, _)| k.clone())
            .collect();

        for uuid in expired {
            if let Some(item) = queue.remove(&uuid) {
                to_trigger.push(item);
            }
        }
    }

    for item in to_trigger {
        if let Ok(Some(reminder)) = reminder_repo::get_by_uuid(&item.reminder_uuid) {
            if reminder.is_enabled {
                // 循环提醒继续触发
                trigger_reminder_internal(app, &reminder, true).await;

                // 如果还是循环模式，重新加入队列
                if reminder.is_loop {
                    if let Some(interval) = reminder.loop_interval {
                        add_loop(&reminder.uuid, interval, item.original_triggered_at).await;
                    }
                }
            }
        }
    }
}

/// 检查超时队列
async fn check_timeout_queue(app: &AppHandle) {
    let now = Utc::now();
    let mut timed_out = vec![];

    {
        let mut queue = TIMEOUT_QUEUE.lock().await;
        let expired: Vec<String> = queue.iter()
            .filter(|(_, (triggered_at, timeout_minutes))| {
                let deadline = *triggered_at + chrono::Duration::minutes(*timeout_minutes as i64);
                deadline <= now
            })
            .map(|(k, _)| k.clone())
            .collect();

        for uuid in expired {
            queue.remove(&uuid);
            timed_out.push(uuid);
        }
    }

    for uuid in timed_out {
        if let Ok(Some(reminder)) = reminder_repo::get_by_uuid(&uuid) {
            handle_timeout(app, &reminder).await;
        }
    }
}

/// 处理超时
async fn handle_timeout(app: &AppHandle, reminder: &Reminder) {
    // 发送超时事件到前端
    let _ = app.emit("reminder-timeout", reminder.clone());

    // 发送 Server酱通知
    if reminder.notify_on_timeout {
        send_serverchan_notification(
            &format!("提醒超时: {}", reminder.title),
            &format!("提醒「{}」已超时未完成", reminder.title),
        ).await;
    }
}

/// 触发提醒
async fn trigger_reminder(app: &AppHandle, reminder: &Reminder) {
    match reminder_repo::claim_trigger(reminder) {
        Ok(true) => trigger_reminder_internal(app, reminder, false).await,
        Ok(false) => (), // 读取后已在其他窗口或进程中更改
        Err(e) => eprintln!("[调度器] 记录触发时间失败: {}", e),
    }
}

/// 触发提醒内部实现
async fn trigger_reminder_internal(app: &AppHandle, reminder: &Reminder, is_repeat: bool) {
    let now = Utc::now();

    // 打印日志，确认任务被触发
    println!("========================================");
    println!("[提醒触发] {} - {}", Local::now().format("%Y-%m-%d %H:%M:%S"), reminder.title);
    println!("========================================");

    // 托盘图标闪动
    tray::start_tray_flash(app).await;

    // 记录触发日志
    if let Err(e) = reminder_log_repo::create_triggered(
        &reminder.uuid,
        if is_repeat { Some("重复提醒".to_string()) } else { None },
    ) {
        eprintln!("Failed to create trigger log: {}", e);
    }

    // 显示独立弹窗（在屏幕右下角/右上角）
    println!("[提醒触发] 正在创建弹窗窗口: {}", reminder.uuid);
    match popup::show_reminder_popup(app, &reminder.uuid) {
        Ok(_) => println!("[提醒触发] 弹窗创建成功"),
        Err(e) => {
            eprintln!("[提醒触发] 弹窗创建失败: {}", e);
            // 如果弹窗失败，回退到显示主窗口
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
    }

    // 如果有超时设置，加入超时检测队列
    if let Some(timeout_minutes) = reminder.timeout_minutes {
        if timeout_minutes > 0 && reminder.notify_on_timeout {
            add_timeout_check(&reminder.uuid, timeout_minutes).await;
        }
    }

    // 如果是循环提醒，加入循环队列
    if reminder.is_loop {
        if let Some(interval) = reminder.loop_interval {
            add_loop(&reminder.uuid, interval, now).await;
        }
    }

    // 发送 Server酱通知
    if reminder.notify_on_trigger {
        // 网络恢复可能晚于系统唤醒，不要阻塞其他待补发的弹窗。
        let title = format!("提醒触发: {}", reminder.title);
        let content = reminder.content.clone();
        tauri::async_runtime::spawn(async move {
            send_serverchan_notification(&title, &content).await;
        });
    }
}

/// 发送 Server酱通知
async fn send_serverchan_notification(title: &str, content: &str) {
    let (domain, sendkey) = match settings_repo::get_all() {
        Ok(settings) => (settings.serverchan_domain, settings.serverchan_sendkey),
        Err(_) => (None, None),
    };

    if let Some(key) = sendkey {
        if !key.is_empty() {
            if let Err(e) = serverchan::send_notification(domain.as_deref(), &key, title, content).await {
                eprintln!("Failed to send Server酱 notification: {}", e);
            }
        }
    }
}

/// 完成提醒（供外部调用）
pub async fn complete_reminder_action(app: &AppHandle, uuid: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let reminder = reminder_repo::get_by_uuid(uuid)?
        .ok_or("Reminder not found")?;

    // 更新完成时间
    reminder_repo::update_completed_at(uuid)?;

    // 记录完成日志
    reminder_log_repo::create(
        uuid,
        LogAction::Completed,
        Utc::now(),
        None,
        None,
    )?;

    // 从各种队列中移除
    remove_loop(uuid).await;
    remove_snooze(uuid).await;
    remove_timeout_check(uuid).await;

    // 发送完成通知
    if reminder.notify_on_complete {
        send_serverchan_notification(
            &format!("提醒完成: {}", reminder.title),
            &format!("提醒「{}」已完成", reminder.title),
        ).await;
    }

    // 发送完成事件到前端
    let _ = app.emit("reminder-completed", uuid.to_string());

    Ok(())
}

/// 延迟提醒（供外部调用）
pub async fn snooze_reminder_action(
    _app: &AppHandle,
    uuid: &str,
    minutes: i32,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let now = Utc::now();
    let snooze_until = now + chrono::Duration::minutes(minutes as i64);

    // 记录延迟日志
    reminder_log_repo::create(
        uuid,
        LogAction::Snoozed,
        now,
        Some(snooze_until),
        Some(format!("延迟 {} 分钟", minutes)),
    )?;

    // 从循环队列移除（延迟优先）
    remove_loop(uuid).await;

    // 从超时队列移除（重新计时）
    remove_timeout_check(uuid).await;

    // 加入延迟队列
    add_snooze(uuid, minutes, now).await;

    Ok(())
}

/// 关闭提醒（供外部调用）
pub async fn dismiss_reminder_action(
    app: &AppHandle,
    uuid: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let reminder = reminder_repo::get_by_uuid(uuid)?
        .ok_or("Reminder not found")?;

    let now = Utc::now();

    // 记录关闭日志
    reminder_log_repo::create(
        uuid,
        LogAction::Dismissed,
        now,
        None,
        None,
    )?;

    // 从延迟队列移除
    remove_snooze(uuid).await;

    // 从超时队列移除
    remove_timeout_check(uuid).await;

    // 处理 repeat_on_close 逻辑
    if reminder.repeat_on_close {
        if let Some(interval) = reminder.repeat_interval {
            // 加入延迟队列，间隔指定时间后再次提醒
            add_snooze(uuid, interval, now).await;
        }
    } else {
        // 如果不是 repeat_on_close，也从循环队列移除
        remove_loop(uuid).await;
    }

    // 发送关闭事件到前端
    let _ = app.emit("reminder-dismissed", uuid.to_string());

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::database::test_database;
    use chrono::TimeZone;
    use serde_json::json;

    fn local(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 2, day, hour, minute, 0).unwrap()
    }

    fn daily() -> Reminder {
        let mut conn = test_database();
        let rows = serde_json::from_value(json!([{
            "uuid": uuid::Uuid::new_v4(), "title":"喝水", "remindTime":"10:30",
            "remindType":"daily", "isEnabled":true, "sortOrder":0
        }])).unwrap();
        reminder_repo::import_configs(&mut conn, rows).unwrap();
        let mut r = reminder_repo::read_all(&conn).unwrap().remove(0);
        r.updated_at = local(1, 9, 0).to_utc();
        r.created_at = r.updated_at;
        r
    }

    #[test]
    fn catch_up_today_once_without_replaying_previous_days() {
        let mut r = daily();
        assert!(!is_due_today(&r, local(25, 10, 29)));
        assert!(is_due_today(&r, local(25, 10, 30)));
        assert!(is_due_today(&r, local(25, 11, 0)));
        r.last_triggered_at = Some(local(25, 11, 0).to_utc());
        assert!(!is_due_today(&r, local(25, 23, 59)));
        assert!(!is_due_today(&r, local(27, 0, 1)));
        assert!(is_due_today(&r, local(27, 13, 0)));
        r.remind_type = RemindType::Once;
        assert!(!is_due_today(&r, local(27, 13, 0)));
        r.last_triggered_at = None;
        assert!(is_due_today(&r, local(27, 13, 0)));
    }

    #[test]
    fn skip_inactive_and_newly_scheduled_past_times() {
        let mut r = daily();
        r.is_enabled = false;
        assert!(!is_due_today(&r, local(25, 12, 0)));
        r.is_enabled = true;
        r.updated_at = local(25, 11, 0).to_utc();
        assert!(!is_due_today(&r, local(25, 12, 0)));
        assert!(is_due_today(&r, local(26, 12, 0)));
        r.deleted_at = Some(local(26, 9, 0).to_utc());
        assert!(!is_due_today(&r, local(26, 12, 0)));
    }

    #[test]
    fn catch_up_respects_weekdays_and_short_months() {
        let mut r = daily();
        r.remind_type = RemindType::Weekday;
        r.weekdays = Some(vec![5]);
        assert!(is_due_today(&r, local(27, 12, 0)));
        assert!(!is_due_today(&r, local(28, 12, 0)));
        r.remind_type = RemindType::Monthly;
        r.monthdays = Some(vec![31]);
        assert!(!is_due_today(&r, local(27, 12, 0)));
        assert!(is_due_today(&r, local(28, 12, 0)));
    }
}
