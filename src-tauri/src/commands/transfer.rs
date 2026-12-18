use crate::models::reminder::{RemindType, Reminder, ReminderConfig, ReminderLink};
use crate::storage::{database::get_connection, reminder_repo};
use crate::utils::time::parse_time;
use chrono::Local;
use rfd::AsyncFileDialog;
use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;

const VERSION: u32 = 1;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Backup {
    version: u32,
    reminders: Vec<ReminderConfig>,
}

#[derive(Serialize)]
pub struct ImportResult {
    imported: usize,
    skipped: usize,
}

fn validate(item: &ReminderConfig) -> Result<(), String> {
    let rule = &item.rule;
    if rule.title.trim().is_empty() {
        return Err("标题为空".into());
    }
    if rule.remind_time.len() != 5 || parse_time(&rule.remind_time).is_none() {
        return Err("时间应为 HH:MM".into());
    }
    let valid_days = |days: &Option<Vec<u8>>, max: u8| {
        days.as_ref()
            .is_some_and(|v| !v.is_empty() && v.iter().all(|d| (1..=max).contains(d)))
    };
    match rule.remind_type {
        None => return Err("缺少重复规则".into()),
        Some(RemindType::Weekday) if !valid_days(&rule.weekdays, 7) => {
            return Err("星期无效".into())
        }
        Some(RemindType::Monthly) if !valid_days(&rule.monthdays, 31) => {
            return Err("每月日期无效".into())
        }
        _ => {}
    }
    ReminderLink::validate_links(&rule.links)?;
    for link in rule.links.iter().flatten() {
        if link.name.trim().is_empty()
            || link.url.trim().is_empty()
            || reqwest::Url::parse(&link.url)
                .is_ok_and(|u| !matches!(u.scheme(), "http" | "https" | "mailto"))
        {
            return Err("快捷链接无效，请使用网页或邮件链接".into());
        }
    }
    for (enabled, minutes) in [
        (rule.is_loop, rule.loop_interval),
        (rule.repeat_on_close, rule.repeat_interval),
        (rule.notify_on_timeout, rule.timeout_minutes),
    ] {
        if enabled == Some(true) && minutes.unwrap_or_default() <= 0 {
            return Err("间隔必须为正整数".into());
        }
    }
    Ok(())
}

impl Backup {
    fn new(rows: Vec<Reminder>) -> Result<Self, String> {
        let reminders = rows
            .into_iter()
            .map(ReminderConfig::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "提醒标识无效")?;
        Ok(Self {
            version: VERSION,
            reminders,
        })
    }

    fn check(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err("不支持此备份版本，请更新叮咚后重试".into());
        }
        for (i, item) in self.reminders.iter().enumerate() {
            validate(item).map_err(|e| format!("第 {} 条提醒{}，请检查后重试", i + 1, e))?;
        }
        Ok(())
    }

    fn parse(data: &[u8]) -> Result<Self, String> {
        let backup: Self =
            serde_json::from_slice(data).map_err(|_| "文件格式无效，请选择叮咚导出的 JSON 文件")?;
        backup.check()?;
        Ok(backup)
    }
}

fn dialog(window: &WebviewWindow) -> AsyncFileDialog {
    AsyncFileDialog::new()
        .set_parent(window)
        .add_filter("叮咚提醒", &["json"])
}

#[tauri::command]
pub async fn export_reminders(window: WebviewWindow) -> Result<Option<usize>, String> {
    let backup = Backup::new(reminder_repo::get_all().map_err(|_| "读取提醒失败")?)?;
    if backup.reminders.is_empty() {
        return Err("还没有可导出的提醒".into());
    }
    backup.check()?;
    let bytes = serde_json::to_vec_pretty(&backup).map_err(|_| "生成备份失败")?;
    if bytes.len() > MAX_BYTES {
        return Err("备份超过 16 MB，请精简提醒内容".into());
    }
    let name = format!("叮咚提醒-{}.json", Local::now().format("%Y%m%d-%H%M%S"));
    let Some(file) = dialog(&window)
        .set_title("导出提醒")
        .set_file_name(name)
        .save_file()
        .await
    else {
        return Ok(None);
    };
    if !file
        .path()
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err("请使用 .json 扩展名保存文件".into());
    }
    tokio::fs::write(file.path(), bytes)
        .await
        .map_err(|_| "无法写入，请检查保存位置和磁盘空间")?;
    Ok(Some(backup.reminders.len()))
}

#[tauri::command]
pub async fn import_reminders(window: WebviewWindow) -> Result<Option<ImportResult>, String> {
    use tokio::io::AsyncReadExt;
    let Some(file) = dialog(&window).set_title("导入提醒").pick_file().await else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    tokio::fs::File::open(file.path())
        .await
        .map_err(|_| "无法打开备份文件")?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "读取备份失败")?;
    if bytes.len() > MAX_BYTES {
        return Err("文件超过 16 MB，请检查是否选择了正确的备份".into());
    }
    let backup = Backup::parse(&bytes)?;
    let total = backup.reminders.len();
    let imported =
        reminder_repo::import_configs(&mut get_connection().lock().unwrap(), backup.reminders)
            .map_err(|_| "导入失败，未写入任何提醒")?;
    Ok(Some(ImportResult {
        imported,
        skipped: total - imported,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::database::{init_test_database, test_database};
    use crate::storage::reminder_repo::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn migrate_between_databases_and_skip_local_edits() {
        init_test_database();
        let once = create(
            from_value(json!({
                "title":"喝水", "remindTime":"10:30", "remindType":"once"
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(claim_trigger(&once).unwrap());
        assert!(!claim_trigger(&once).unwrap());
        let edited = update(
            from_value(json!({
                "uuid":once.uuid, "remindTime":"10:30", "title":"喝水（已改）"
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(edited.last_triggered_at.is_some());
        let weekly = create(from_value(json!({
            "title":"周报", "content":"提交周报", "remindTime":"18:15",
            "remindType":"weekday", "weekdays":[1,5],
            "links":[{"name":"网站", "url":"https://example.com"}],
            "isLoop":true, "loopInterval":30, "repeatOnClose":true, "repeatInterval":5,
            "notifyOnTrigger":true, "notifyOnComplete":true, "notifyOnTimeout":true, "timeoutMinutes":45
        })).unwrap()).unwrap();
        toggle_enabled(&weekly.uuid).unwrap();
        update_sort_orders(&[weekly.uuid.clone(), once.uuid.clone()]).unwrap();
        let deleted =
            create(from_value(json!({"title":"已删除","remindTime":"09:00"})).unwrap()).unwrap();
        soft_delete(&deleted.uuid).unwrap();
        let source = Backup::new(get_all().unwrap()).unwrap();
        let data = serde_json::to_vec_pretty(&source).unwrap();
        let json = to_value(&source).unwrap();
        assert_eq!(json["reminders"][0]["isEnabled"], false);
        assert_eq!(json["reminders"][0]["weekdays"], json!([1, 5]));
        assert!(json["reminders"][0].get("userId").is_none());
        assert!(json["reminders"][0].get("syncStatus").is_none());
        let mut destination = test_database();
        let import = |conn: &mut rusqlite::Connection| {
            import_configs(conn, Backup::parse(&data).unwrap().reminders).unwrap()
        };
        assert_eq!(import(&mut destination), 2);
        let restored = Backup::new(read_all(&destination).unwrap()).unwrap();
        assert_eq!(to_value(restored).unwrap(), json);
        destination
            .execute("UPDATE reminders SET title = '保留本地修改'", [])
            .unwrap();
        assert_eq!(import(&mut destination), 0);
        assert!(read_all(&destination)
            .unwrap()
            .iter()
            .all(|r| r.title == "保留本地修改"));
        destination
            .execute(
                "UPDATE reminders SET deleted_at=updated_at WHERE uuid=?",
                [&weekly.uuid],
            )
            .unwrap();
        assert_eq!(import(&mut destination), 1);
        let rows = read_all(&destination).unwrap();
        assert_eq!(rows[0].title, "周报");
        assert_eq!(rows[1].title, "保留本地修改");

        let changed =
            update(from_value(json!({"uuid":once.uuid,"remindTime":"11:00"})).unwrap()).unwrap();
        assert!(changed.last_triggered_at.is_none());
    }

    fn sample() -> serde_json::Value {
        json!({
            "uuid":uuid::Uuid::new_v4(), "title":"测试", "isEnabled":true, "sortOrder":0,
            "remindTime":"10:30","remindType":"monthly","monthdays":[31]
        })
    }

    #[test]
    fn reject_invalid_files_and_unsupported_versions() {
        assert!(Backup::parse(b"not a backup").is_err());
        assert!(Backup::parse(br#"{"version":2,"reminders":[]}"#).is_err());
        for (key, bad) in [
            ("uuid", json!("invalid")),
            ("monthdays", json!([32])),
            ("remindTime", json!("25:30")),
            ("isLoop", json!(true)),
            ("remindType", json!("unknown")),
            ("title", json!(" ")),
            ("links", json!([{"name":"bad","url":"file:///test"}])),
        ] {
            let mut invalid = sample();
            invalid[key] = bad;
            let bytes =
                serde_json::to_vec(&json!({"version":1,"reminders":[sample(),invalid]})).unwrap();
            assert!(Backup::parse(&bytes).is_err(), "{key}");
        }
    }

    #[test]
    fn rollback_partial_writes() {
        let mut conn = test_database();
        conn.execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON reminders WHEN NEW.title='拒绝'
            BEGIN SELECT RAISE(ABORT,'test'); END;",
        )
        .unwrap();
        let mut second = sample();
        second["title"] = json!("拒绝");
        let rows = from_value(json!([sample(), second])).unwrap();
        assert!(import_configs(&mut conn, rows).is_err());
        assert!(read_all(&conn).unwrap().is_empty());
    }
}
