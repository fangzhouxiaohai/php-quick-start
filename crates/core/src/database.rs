use crate::{models::Project, state::State};
use anyhow::{Context, Result};
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{
    mysql::{MySqlConnectOptions, MySqlPoolOptions},
    Column, Row, TypeInfo, ValueRef,
};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbConnection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub tls: bool,
}
pub async fn pool(s: &State, c: &DbConnection) -> Result<sqlx::MySqlPool> {
    let password = s.secret(&format!("db:{}", c.id)).unwrap_or_default();
    let opts = MySqlConnectOptions::new()
        .host(&c.host)
        .port(c.port)
        .username(&c.username)
        .password(&password)
        .ssl_mode(if c.tls {
            sqlx::mysql::MySqlSslMode::VerifyIdentity
        } else {
            sqlx::mysql::MySqlSslMode::Disabled
        });
    let opts = if c.database.is_empty() {
        opts
    } else {
        opts.database(&c.database)
    };
    Ok(MySqlPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(opts)
        .await?)
}
pub fn identifier(value: &str) -> Result<String> {
    anyhow::ensure!(
        !value.is_empty() && value.len() <= 64 && !value.contains(['\0', '\n', '\r']),
        "标识符无效"
    );
    Ok(format!("`{}`", value.replace('`', "``")))
}
pub async fn query(s: &State, id: &str, sql: &str) -> Result<Value> {
    anyhow::ensure!(
        !sql.trim().is_empty() && sql.len() <= 1_000_000,
        "SQL 为空或过长"
    );
    let c = s.get::<DbConnection>("connection", id)?;
    let pool = pool(s, &c).await?;
    let started = std::time::Instant::now();
    let mut rows = vec![];
    let mut columns = vec![];
    let mut count = 0;
    let mut stream = sqlx::raw_sql(sql).fetch_many(&pool);
    while let Some(result) = stream.try_next().await? {
        match result {
            sqlx::Either::Left(done) => {
                count += done.rows_affected();
            }
            sqlx::Either::Right(row) => {
                if columns.is_empty() {
                    columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                let vals = row
                    .columns()
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        if row.try_get_raw(i).is_ok_and(|v| v.is_null()) {
                            return Value::Null;
                        }
                        let name = c.type_info().name();
                        if ["TINYINT", "SMALLINT", "INT", "MEDIUMINT", "BIGINT"].contains(&name) {
                            if let Ok(v) = row.try_get::<i64, _>(i) {
                                return json!(v);
                            }
                        }
                        if let Ok(v) = row.try_get::<String, _>(i) {
                            return json!(v);
                        }
                        if name.contains("DECIMAL") {
                            if let Ok(v) = row.try_get_unchecked::<String, _>(i) {
                                return json!(v);
                            }
                        }
                        if let Ok(v) = row.try_get::<u64, _>(i) {
                            return json!(v);
                        }
                        if let Ok(v) = row.try_get::<f64, _>(i) {
                            return json!(v);
                        }
                        if let Ok(v) = row.try_get::<chrono::NaiveDateTime, _>(i) {
                            return json!(v.to_string());
                        }
                        if let Ok(v) = row.try_get::<chrono::NaiveDate, _>(i) {
                            return json!(v.to_string());
                        }
                        if let Ok(v) = row.try_get::<Vec<u8>, _>(i) {
                            if let Ok(text) = std::str::from_utf8(&v) {
                                if text
                                    .chars()
                                    .all(|c| !c.is_control() || ['\n', '\r', '\t'].contains(&c))
                                {
                                    return json!(text);
                                }
                            }
                            return json!(format!("0x{}", hex::encode(v)));
                        }
                        json!(format!("[{name}]"))
                    })
                    .collect::<Vec<_>>();
                rows.push(vals);
                if rows.len() >= 1000 {
                    break;
                }
            }
        }
    }
    Ok(
        json!({"columns":columns,"rows":rows,"affected":count,"elapsed_ms":started.elapsed().as_millis(),"limit":1000}),
    )
}
pub async fn create_database(s: &State, id: &str, name: &str) -> Result<Value> {
    let quoted = identifier(name)?;
    query(
        s,
        id,
        &format!("CREATE DATABASE {quoted} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
    )
    .await
}
pub async fn table_action(s: &State, id: &str, body: &Value) -> Result<Value> {
    let table = body["table"].as_str().context("缺少表名")?;
    let quoted = identifier(table)?;
    let c = s.get::<DbConnection>("connection", id)?;
    let pool = pool(s, &c).await?;
    let schema = sqlx::query(&format!("SHOW FULL COLUMNS FROM {quoted}"))
        .fetch_all(&pool)
        .await?;
    let mut names = vec![];
    let mut keys = vec![];
    for row in &schema {
        let field = row.try_get_unchecked::<String, _>("Field")?;
        if row.try_get_unchecked::<String, _>("Key")? == "PRI" {
            keys.push(field.clone());
        }
        names.push(field);
    }
    let operation = body["operation"].as_str().unwrap_or("read");
    if operation == "read" {
        let offset = body["offset"].as_u64().unwrap_or(0).min(1_000_000);
        let mut r = query(
            s,
            id,
            &format!("SELECT * FROM {quoted} LIMIT 100 OFFSET {offset}"),
        )
        .await?;
        r["primary_keys"] = json!(keys);
        r["fields"] = json!(names);
        return Ok(r);
    }
    let values = body["values"].as_object().context("缺少字段值")?;
    anyhow::ensure!(values.keys().all(|k| names.contains(k)), "字段不存在");
    anyhow::ensure!(
        values
            .values()
            .all(|v| v.is_string() || v.is_number() || v.is_boolean() || v.is_null()),
        "字段值格式无效"
    );
    let value_string = |v: &Value| -> Option<String> {
        if v.is_null() {
            None
        } else {
            Some(
                v.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| v.to_string()),
            )
        }
    };
    if operation == "insert" {
        anyhow::ensure!(!values.is_empty(), "至少填写一个字段");
        let cols = values
            .keys()
            .map(|k| identifier(k))
            .collect::<Result<Vec<_>>>()?
            .join(",");
        let placeholders = vec!["?"; values.len()].join(",");
        let sql = format!("INSERT INTO {quoted} ({cols}) VALUES ({placeholders})");
        let mut q = sqlx::query(&sql);
        for v in values.values() {
            q = q.bind(value_string(v));
        }
        let done = q.execute(&pool).await?;
        return Ok(json!({"affected":done.rows_affected()}));
    }
    anyhow::ensure!(
        !keys.is_empty(),
        "此表没有主键，禁止直接编辑或删除行；请使用明确条件的 SQL"
    );
    let original = body["key"].as_object().context("缺少原始主键")?;
    anyhow::ensure!(
        original.len() == keys.len()
            && keys
                .iter()
                .all(|k| original.contains_key(k) && !original[k].is_null()),
        "必须提供完整非空主键"
    );
    let where_sql = keys
        .iter()
        .map(|k| Ok(format!("{} = ?", identifier(k)?)))
        .collect::<Result<Vec<_>>>()?
        .join(" AND ");
    let sql = if operation == "delete" {
        format!("DELETE FROM {quoted} WHERE {where_sql} LIMIT 1")
    } else {
        anyhow::ensure!(
            operation == "update" && !values.is_empty(),
            "未知操作或未填写字段"
        );
        let sets = values
            .keys()
            .map(|k| Ok(format!("{} = ?", identifier(k)?)))
            .collect::<Result<Vec<_>>>()?
            .join(",");
        format!("UPDATE {quoted} SET {sets} WHERE {where_sql} LIMIT 1")
    };
    let mut q = sqlx::query(&sql);
    if operation == "update" {
        for v in values.values() {
            q = q.bind(value_string(v));
        }
    }
    for k in &keys {
        q = q.bind(value_string(&original[k]));
    }
    let done = q.execute(&pool).await?;
    Ok(json!({"affected":done.rows_affected()}))
}
pub async fn prepare_project(s: &State, p: &Project) -> Result<()> {
    let secret_id = format!("mysql-admin:{}", p.id);
    let saved = s.secret(&secret_id).ok();
    let password = saved.clone().unwrap_or_default();
    let opts = MySqlConnectOptions::new()
        .host("127.0.0.1")
        .port(p.db_port)
        .username("root")
        .password(&password);
    let pool = MySqlPoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    sqlx::raw_sql("SET SESSION sql_mode='NO_BACKSLASH_ESCAPES'")
        .execute(&pool)
        .await?;
    let db = identifier(&p.database)?;
    sqlx::query(&format!(
        "CREATE DATABASE IF NOT EXISTS {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"
    ))
    .execute(&pool)
    .await?;
    let username = if p.db_user.is_empty() {
        format!("pqs_{}", &p.id[..8])
    } else {
        p.db_user.clone()
    };
    anyhow::ensure!(
        username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "数据库账号无效"
    );
    let user_password = s
        .secret(&format!("project-db:{}", p.id))
        .unwrap_or_else(|_| uuid::Uuid::new_v4().simple().to_string());
    // Passwords may be user defined. Use a known SQL mode and an escaped literal.
    sqlx::raw_sql(&format!(
        "CREATE USER IF NOT EXISTS '{username}'@'127.0.0.1' IDENTIFIED BY {}",
        crate::credentials::sql_literal(&user_password)
    ))
    .execute(&pool)
    .await?;
    s.store_secret(&format!("project-db:{}", p.id), &user_password)?;
    sqlx::query(&format!(
        "GRANT ALL PRIVILEGES ON {db}.* TO '{username}'@'127.0.0.1'"
    ))
    .execute(&pool)
    .await?;
    s.store_secret(&format!("project-db:{}", p.id), &user_password)?;
    if saved.is_none() {
        let admin = uuid::Uuid::new_v4().simple().to_string();
        sqlx::query(&format!(
            "ALTER USER 'root'@'localhost' IDENTIFIED BY '{admin}'"
        ))
        .execute(&pool)
        .await?;
        s.store_secret(&secret_id, &admin)?;
    }
    let c = DbConnection {
        id: p.id.clone(),
        name: format!("{} · MySQL", p.name),
        host: "127.0.0.1".into(),
        port: p.db_port,
        username: username.clone(),
        database: p.database.clone(),
        tls: false,
    };
    s.store_secret(&format!("db:{}", c.id), &user_password)?;
    s.put("connection", &c.id, &c)?;
    if [
        "Laravel",
        "Symfony",
        "ThinkPHP",
        "CodeIgniter",
        "Slim",
        "原生 PHP",
    ]
    .contains(&p.framework.as_str())
    {
        let mut values = vec![
            ("DB_CONNECTION", "mysql".into()),
            ("DB_HOST", "127.0.0.1".into()),
            ("DB_PORT", p.db_port.to_string()),
            ("DB_DATABASE", p.database.clone()),
            ("DB_USERNAME", username.clone()),
            ("DB_PASSWORD", user_password.clone()),
        ];
        if p.framework == "ThinkPHP" {
            values.extend([
                ("DB_TYPE", "mysql".into()),
                ("DB_NAME", p.database.clone()),
                ("DB_USER", username),
                ("DB_PASS", user_password),
            ]);
        }
        crate::projects::env_update(std::path::Path::new(&p.path), &values)?;
    }
    Ok(())
}

pub async fn initialize_project(s: &State, p: &Project, task: &str) -> Result<bool> {
    if p.database_init_file.is_empty() || p.database_mode == "external" {
        return Ok(false);
    }
    let root = std::path::Path::new(&p.path).canonicalize()?;
    let path = root.join(&p.database_init_file).canonicalize()?;
    anyhow::ensure!(
        path.starts_with(&root) && path.is_file(),
        "初始化脚本必须在后端项目目录内"
    );
    anyhow::ensure!(
        path.metadata()?.len() <= 10 * 1024 * 1024,
        "初始化脚本超过 10 MB，需使用数据库工具导入"
    );
    let c = s.get::<DbConnection>("connection", &p.id)?;
    let pool = pool(s, &c).await?;
    let tables: Vec<sqlx::mysql::MySqlRow> = sqlx::query("SHOW TABLES").fetch_all(&pool).await?;
    if !tables.is_empty() {
        anyhow::ensure!(
            s.meta(&format!("database-initializing:{}", p.id))
                .as_deref()
                != Some("true"),
            "上次初始化未完整结束，已保留数据；请先检查表结构或选择不执行初始化脚本"
        );
        s.log(task, "数据库已有数据表，保留现有数据，不执行初始脚本");
        pool.close().await;
        return Ok(false);
    }
    s.log(
        task,
        &format!("向空数据库导入初始化脚本 {}", p.database_init_file),
    );
    let sql = std::fs::read_to_string(path)?;
    // Run with the project account, which has privileges only on this project's database.
    s.set_meta(&format!("database-initializing:{}", p.id), "true")?;
    let result = sqlx::raw_sql(&sql).execute(&pool).await;
    pool.close().await;
    result.context("数据库初始化未完成；已保留现有数据，请检查日志与表结构后再操作")?;
    s.set_meta(&format!("database-initializing:{}", p.id), "false")?;
    s.set_meta(&format!("database-initialized:{}", p.id), "true")?;
    Ok(true)
}

pub async fn backup(s: &State, project: &Project, task: &str) -> Result<()> {
    let runtime = crate::runtime::find(s, "mysql", &project.mysql)?;
    let bin = std::path::Path::new(&runtime.bin)
        .parent()
        .context("MySQL 工具目录无效")?
        .join(if cfg!(windows) {
            "mysqldump.exe"
        } else {
            "mysqldump"
        });
    anyhow::ensure!(bin.exists(), "缺少匹配版本的 mysqldump");
    let c = s.get::<DbConnection>("connection", &project.id)?;
    let password = s.secret(&format!("db:{}", c.id))?;
    let credentials = s
        .root
        .join("cache")
        .join(format!("dump-{}.cnf", uuid::Uuid::new_v4()));
    anyhow::ensure!(!password.contains(['\n', '\r']), "密码格式不适用于备份配置");
    crate::state::private_file(
        &credentials,
        format!(
            "[client]\nhost={}\nport={}\nuser={}\npassword=\"{}\"\n",
            c.host,
            c.port,
            c.username,
            password.replace('\\', "\\\\").replace('"', "\\\"")
        )
        .as_bytes(),
    )?;
    let dest = s.root.join("backups").join(format!(
        "{}-{}.sql",
        project.id,
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    ));
    let result = crate::runtime::run(
        s,
        task,
        &bin,
        &[
            format!("--defaults-extra-file={}", credentials.display()),
            "--single-transaction".into(),
            "--no-tablespaces".into(),
            format!("--result-file={}", dest.display()),
            c.database,
        ],
        None,
        &[],
    )
    .await;
    let _ = std::fs::remove_file(credentials);
    if result.is_ok() {
        s.log(
            task,
            &format!("备份完成：{}", dest.file_name().unwrap().to_string_lossy()),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers() {
        assert_eq!(identifier("a`b").unwrap(), "`a``b`");
        assert!(identifier("").is_err());
    }
}
