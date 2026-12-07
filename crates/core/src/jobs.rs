use crate::{models::*, state::State};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use std::{path::Path, str::FromStr};

pub fn next(cron: &str, tz: &str, after: DateTime<Utc>) -> Result<String> {
    anyhow::ensure!(
        cron.split_whitespace().count() == 5,
        "请使用五字段 cron：分 时 日 月 周"
    );
    let tz: chrono_tz::Tz = tz.parse().map_err(|_| anyhow::anyhow!("时区无效"))?;
    let schedule = cron::Schedule::from_str(&format!("0 {cron}"))?;
    Ok(schedule
        .after(&after.with_timezone(&tz))
        .next()
        .context("未来没有执行时间")?
        .with_timezone(&Utc)
        .to_rfc3339())
}
pub fn save(s: &State, mut job: Job) -> Result<Job> {
    if job.id.is_empty() {
        job.id = uuid::Uuid::new_v4().to_string();
        job.system = false;
    } else if let Ok(old) = s.get::<Job>("job", &job.id) {
        anyhow::ensure!(
            !old.system || job.kind == old.kind && job.project_id == old.project_id,
            "不能改变系统任务类型和关联项目"
        );
        job.system = old.system;
    }
    anyhow::ensure!(
        ["php", "command", "framework", "backup", "ssl"].contains(&job.kind.as_str()),
        "不支持的任务类型"
    );
    anyhow::ensure!(
        !job.name.trim().is_empty() && job.name.len() < 200,
        "任务名称不能为空或过长"
    );
    anyhow::ensure!(
        job.timeout > 0 && job.timeout <= 3600,
        "任务超时应为 1～3600 秒"
    );
    if !job.project_id.is_empty() {
        let _ = s.get::<Project>("project", &job.project_id)?;
    }
    job.next_run = if job.enabled {
        Some(next(&job.cron, &job.timezone, Utc::now())?)
    } else {
        None
    };
    s.put("job", &job.id, &job)?;
    Ok(job)
}
pub fn launch(s: State, id: String) -> Result<Task> {
    let job = s.get::<Job>("job", &id)?;
    let task = s.task(&job.name, "schedule")?;
    let t = task.id.clone();
    s.set_meta(&format!("task-operation:{}", task.id), &format!("job:{id}"))?;
    let st = s.clone();
    let handle = tokio::spawn(async move {
        let s = st;
        let key = format!("job:{id}");
        if !s.operations.lock().await.insert(key.clone()) {
            s.finish(&t, &Err(anyhow::anyhow!("任务正在执行，不允许重复运行")));
            return;
        }
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(job.timeout),
            execute(&s, &job, &t),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("任务超时，已取消")));
        if let Ok(mut current) = s.get::<Job>("job", &id) {
            current.last_run = Some(Utc::now().to_rfc3339());
            current.last_result = if result.is_ok() { "success" } else { "failed" }.into();
            let _ = s.put("job", &id, &current);
        }
        s.finish(&t, &result);
        s.operations.lock().await.remove(&key);
    });
    s.abort_handles
        .lock()
        .unwrap()
        .insert(task.id.clone(), handle.abort_handle());
    Ok(task)
}
async fn execute(s: &State, j: &Job, task: &str) -> Result<()> {
    let p = if j.project_id.is_empty() {
        None
    } else {
        Some(s.get::<Project>("project", &j.project_id)?)
    };
    match j.kind.as_str() {
        "ssl" => crate::ssl::renew(s, p.as_ref().context("缺少关联项目")?, task).await,
        "backup" => crate::database::backup(s, p.as_ref().context("缺少关联项目")?, task).await,
        "php" | "framework" => {
            let p = p.context("请选择项目")?;
            let php = crate::runtime::find(s, "php", &p.php)?;
            let file = if j.kind == "framework" {
                Path::new(&p.path).join("artisan")
            } else {
                Path::new(&p.path).join(&j.command)
            }
            .canonicalize()?;
            anyhow::ensure!(
                file.starts_with(Path::new(&p.path).canonicalize()?),
                "脚本必须位于项目目录内"
            );
            let mut args = vec![file.to_string_lossy().into_owned()];
            if j.kind == "framework" {
                args.push("schedule:run".into());
            } else {
                args.extend(j.args.clone());
            }
            crate::runtime::run(
                s,
                task,
                Path::new(&php.bin),
                &args,
                Some(Path::new(&p.path)),
                &[],
            )
            .await
        }
        "command" => {
            anyhow::ensure!(!j.command.is_empty(), "执行程序不能为空");
            let cwd = p.as_ref().map(|p| Path::new(&p.path));
            crate::runtime::run(s, task, Path::new(&j.command), &j.args, cwd, &[]).await
        }
        _ => anyhow::bail!("未知任务类型"),
    }
}
pub fn start_scheduler(s: State) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            timer.tick().await;
            for mut j in s.list::<Job>("job").unwrap_or_default() {
                if !j.enabled {
                    continue;
                }
                let due = j
                    .next_run
                    .as_ref()
                    .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
                    .is_some_and(|v| v <= Utc::now());
                if due {
                    // Commit next occurrence before launching; missed windows coalesce into one execution.
                    j.next_run = next(&j.cron, &j.timezone, Utc::now()).ok();
                    if s.put("job", &j.id, &j).is_ok() {
                        let _ = launch(s.clone(), j.id);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timezone_next() {
        let now = DateTime::parse_from_rfc3339("2026-12-07T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            next("0 2 * * *", "Asia/Shanghai", now).unwrap(),
            "2026-12-07T18:00:00+00:00"
        );
        assert!(next("invalid", "Asia/Shanghai", now).is_err());
        assert!(next("* * * * *", "Bad/Zone", now).is_err());
    }
}
