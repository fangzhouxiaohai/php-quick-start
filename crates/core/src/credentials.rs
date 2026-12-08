use crate::{
    database::DbConnection,
    models::Project,
    services::Service,
    state::{atomic_private_file, private_file, State},
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};

pub fn validate_password(password: &str) -> Result<()> {
    anyhow::ensure!(
        !password.is_empty() && password.len() <= 256 && !password.chars().any(char::is_control),
        "密码不能为空、超过 256 字节或包含控制字符"
    );
    Ok(())
}
pub fn sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
fn owner(svc: &Service) -> &str {
    if svc.project_id.is_empty() {
        &svc.id
    } else {
        &svc.project_id
    }
}
pub fn redis_password(svc: &Service) -> Result<String> {
    redis_password_file(&svc.config)
}
pub fn redis_password_file(path: &std::path::Path) -> Result<String> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (k, v) = line.split_once(char::is_whitespace)?;
            if k != "requirepass" {
                return None;
            }
            let v = v.trim();
            Some(
                serde_json::from_str::<String>(v)
                    .unwrap_or_else(|_| v.trim_matches(['\'', '"']).into()),
            )
        })
        .last()
        .unwrap_or_default())
}
pub fn redis_config(text: &str, password: &str) -> Result<String> {
    let mut lines = text
        .lines()
        .filter(|line| line.trim().split_whitespace().next() != Some("requirepass"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    lines.push(format!("requirepass {}", serde_json::to_string(password)?));
    Ok(lines.join("\n") + "\n")
}
pub struct Redis {
    stream: BufReader<TcpStream>,
}
impl Redis {
    pub async fn connect(port: u16, password: &str) -> Result<Self> {
        let socket = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            TcpStream::connect(("127.0.0.1", port)),
        )
        .await??;
        let mut client = Self {
            stream: BufReader::new(socket),
        };
        if !password.is_empty() {
            client
                .command(&["AUTH", password])
                .await
                .context("Redis 密码认证失败")?;
        }
        Ok(client)
    }
    pub async fn command(&mut self, args: &[&str]) -> Result<String> {
        let mut request = format!("*{}\r\n", args.len()).into_bytes();
        for arg in args {
            request.extend(format!("${}\r\n", arg.len()).as_bytes());
            request.extend(arg.as_bytes());
            request.extend(b"\r\n");
        }
        self.stream.get_mut().write_all(&request).await?;
        let mut response = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.stream.read_line(&mut response),
        )
        .await??;
        anyhow::ensure!(
            !response.starts_with('-'),
            "Redis 拒绝操作，请检查实例权限和配置"
        );
        Ok(response)
    }
}
pub fn info(s: &State, id: &str) -> Result<Value> {
    let svc = s.get::<Service>("service", id)?;
    anyhow::ensure!(
        ["mysql", "redis"].contains(&svc.component.as_str()),
        "此组件不支持密码管理"
    );
    let c = s.get::<DbConnection>("connection", owner(&svc)).ok();
    Ok(
        json!({"component":svc.component,"instance":svc.name,"project":svc.project_id,"username":c.map(|c|c.username),"has_password":if svc.component=="redis"{!redis_password(&svc)?.is_empty()}else{s.secret(&format!("mysql-admin:{}",owner(&svc))).is_ok()}}),
    )
}
pub async fn set(s: &State, id: &str, body: &Value) -> Result<Value> {
    anyhow::ensure!(body["confirmed"] == true, "请确认密码修改");
    let password = body["password"].as_str().context("请输入新密码")?;
    validate_password(password)?;
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目或服务操作正在执行，请稍后修改密码"
    );
    let svc = s.get::<Service>("service", id)?;
    let env_path = if svc.project_id.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(
            s.get::<Project>("project", &svc.project_id)?.path,
        ))
    };
    let env_original = env_path
        .as_ref()
        .filter(|p| p.join(".env").is_file())
        .map(|p| std::fs::read(p.join(".env")))
        .transpose()?;
    match svc.component.as_str() {
        "mysql" => {
            anyhow::ensure!(
                crate::services::running(s, &svc).await,
                "请先启动 MySQL 实例再修改账号密码"
            );
            let owner = owner(&svc);
            let mode = body["account"].as_str().unwrap_or("project");
            anyhow::ensure!(["admin", "project"].contains(&mode), "账号类型无效");
            let admin = s.secret(&format!("mysql-admin:{owner}"))?; // Use a short-lived admin pool. The password is never part of process args or SQL logs.
            let options = sqlx::mysql::MySqlConnectOptions::new()
                .host("127.0.0.1")
                .port(svc.port)
                .username("root")
                .password(&admin)
                .ssl_mode(sqlx::mysql::MySqlSslMode::Disabled);
            let admin_pool = sqlx::mysql::MySqlPoolOptions::new()
                .max_connections(1)
                .acquire_timeout(std::time::Duration::from_secs(10))
                .connect_with(options)
                .await
                .context("MySQL 管理账号连接失败")?;
            let c = s.get::<DbConnection>("connection", owner)?;
            let (username, host, old) = if mode == "admin" {
                ("root".to_string(), "localhost", admin)
            } else {
                (
                    c.username.clone(),
                    "127.0.0.1",
                    s.secret(&format!("project-db:{owner}"))?,
                )
            };
            sqlx::raw_sql("SET SESSION sql_mode='NO_BACKSLASH_ESCAPES'")
                .execute(&admin_pool)
                .await?;
            let alter = |value: &str| {
                format!(
                    "ALTER USER {}@{} IDENTIFIED BY {}",
                    sql_literal(&username),
                    sql_literal(host),
                    sql_literal(value)
                )
            };
            sqlx::raw_sql(&alter(password))
                .execute(&admin_pool)
                .await
                .context("MySQL 修改密码失败")?;
            if mode == "project" {
                if let Some(root) = &env_path {
                    if let Err(e) = crate::projects::env_update(
                        root,
                        &[
                            ("DB_PASSWORD", password.into()),
                            ("DB_PASS", password.into()),
                        ],
                    ) {
                        let _ = sqlx::raw_sql(&alter(&old)).execute(&admin_pool).await;
                        return Err(e.context("项目配置更新失败，已尝试恢复原密码"));
                    }
                }
                if let Err(e) = s
                    .store_secret(&format!("project-db:{owner}"), password)
                    .and_then(|_| s.store_secret(&format!("db:{owner}"), password))
                {
                    let _ = sqlx::raw_sql(&alter(&old)).execute(&admin_pool).await;
                    let _ = s.store_secret(&format!("project-db:{owner}"), &old);
                    let _ = s.store_secret(&format!("db:{owner}"), &old);
                    if let (Some(root), Some(bytes)) = (&env_path, &env_original) {
                        let _ = atomic_private_file(&root.join(".env"), bytes);
                    }
                    return Err(e);
                }
            } else {
                if let Err(e) = s.store_secret(&format!("mysql-admin:{owner}"), password) {
                    let _ = sqlx::raw_sql(&alter(&old)).execute(&admin_pool).await;
                    return Err(e);
                }
            }
            admin_pool.close().await; // No plaintext credentials are persisted with connection records.
        }
        "redis" => {
            let old = redis_password(&svc)?;
            let original = std::fs::read_to_string(&svc.config)?;
            let content = redis_config(&original, password)?;
            let active = crate::services::running(s, &svc).await;
            let mut client = if active {
                Some(Redis::connect(svc.port, &old).await?)
            } else {
                None
            };
            private_file(
                &svc.config.with_extension("credentials-backup"),
                original.as_bytes(),
            )?;
            atomic_private_file(&svc.config, content.as_bytes())?;
            let apply: Result<()> = async {
                if let Some(client) = &mut client {
                    client
                        .command(&["CONFIG", "SET", "requirepass", password])
                        .await?;
                    let mut verify = Redis::connect(svc.port, password).await?;
                    anyhow::ensure!(
                        verify.command(&["PING"]).await?.starts_with("+PONG"),
                        "Redis 新密码验证失败"
                    );
                }
                if let Some(root) = &env_path {
                    crate::projects::env_update(root, &[("REDIS_PASSWORD", password.into())])?;
                }
                s.store_secret(&format!("redis:{id}"), password)?;
                Ok(())
            }
            .await;
            if let Err(e) = apply {
                let _ = atomic_private_file(&svc.config, original.as_bytes());
                if let Some(client) = &mut client {
                    let _ = client
                        .command(&["CONFIG", "SET", "requirepass", &old])
                        .await;
                }
                if let (Some(root), Some(bytes)) = (&env_path, &env_original) {
                    let _ = atomic_private_file(&root.join(".env"), bytes);
                }
                return Err(e);
            }
        }
        _ => anyhow::bail!("此组件不支持密码管理"),
    }
    Ok(json!({"ok":true,"message":"密码已更新，关联连接与项目配置已同步"}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_are_escaped_and_validated() {
        assert!(validate_password("").is_err());
        assert!(validate_password("abc\nsecret").is_err());
        assert!(validate_password("p'a\\ss#中").is_ok());
        assert_eq!(sql_literal("a'b\\c"), "'a''b\\c'");
        let text = redis_config("bind 127.0.0.1\nrequirepass old\n", "p'a\\ss#中").unwrap();
        assert!(text.contains("bind 127.0.0.1"));
        assert_eq!(text.matches("requirepass").count(), 1);
    }
}
