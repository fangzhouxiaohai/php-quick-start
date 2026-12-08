use crate::{database::DbConnection, models::*, state::State as AppState};
use anyhow::{Context, Result};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    body::Bytes,
    extract::{OriginalUri, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub fn router(s: AppState, static_dir: std::path::PathBuf) -> Router {
    Router::new()
        .route("/health", get(|| async { Json(json!({"ok":true})) }))
        .route("/api/{*path}", any(handle))
        .fallback_service(
            tower_http::services::ServeDir::new(&static_dir).not_found_service(
                tower_http::services::ServeFile::new(static_dir.join("index.html")),
            ),
        )
        .layer(axum::extract::DefaultBodyLimit::max(1_100_000))
        .layer(
            tower_http::set_header::SetResponseHeaderLayer::if_not_present(
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                axum::http::HeaderValue::from_static("nosniff"),
            ),
        )
        .layer(
            tower_http::set_header::SetResponseHeaderLayer::if_not_present(
                axum::http::header::X_FRAME_OPTIONS,
                axum::http::HeaderValue::from_static("DENY"),
            ),
        )
        .with_state(s)
}
fn error(status: StatusCode, message: String) -> Response {
    (status, Json(json!({"error":message}))).into_response()
}
fn vstr<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().context(format!("缺少 {key}"))
}
pub fn initialize_admin(s: &AppState, password: &str) -> Result<()> {
    anyhow::ensure!(password.len() >= 12, "管理员密码至少 12 位");
    anyhow::ensure!(s.meta("admin_hash").is_none(), "管理员已经初始化");
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| anyhow::anyhow!("密码哈希失败"))?
        .to_string();
    s.set_meta("admin_hash", &hash)
}
fn authorized(s: &AppState, headers: &HeaderMap) -> bool {
    if headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {}", s.local_token))
    {
        return true;
    }
    if !s.server {
        return false;
    }
    let Some(cookie) = headers.get("cookie").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(token) = cookie
        .split(';')
        .find_map(|v| v.trim().strip_prefix("pqs_session="))
    else {
        return false;
    };
    let key = format!("session:{}", hex::encode(Sha256::digest(token.as_bytes())));
    s.meta(&key)
        .and_then(|v| v.parse::<i64>().ok())
        .is_some_and(|exp| exp > chrono::Utc::now().timestamp())
}
async fn handle(
    State(s): State<AppState>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let path = uri.path().trim_start_matches("/api/");
    if !matches!(method, Method::GET | Method::HEAD) {
        if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) {
            let host = headers
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if origin != format!("http://{host}") && origin != format!("https://{host}") {
                return error(StatusCode::FORBIDDEN, "请求来源不匹配".into());
            }
        }
    }
    let body: Value = if bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => return error(StatusCode::BAD_REQUEST, "JSON 格式错误".into()),
        }
    };
    if path == "auth/status" && method == Method::GET {
        return Json(json!({"authenticated":authorized(&s,&headers),"initialized":s.meta("admin_hash").is_some(),"mode":if s.server{"server"}else{"desktop"}})).into_response();
    }
    if path == "auth/login" && method == Method::POST && s.server {
        if s.meta("login_block_until")
            .and_then(|v| v.parse::<i64>().ok())
            .is_some_and(|t| t > chrono::Utc::now().timestamp())
        {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "登录失败次数过多，请稍后重试".into(),
            );
        }
        let valid = s
            .meta("admin_hash")
            .and_then(|h| {
                PasswordHash::new(&h).ok().map(|p| {
                    Argon2::default()
                        .verify_password(
                            body["password"].as_str().unwrap_or_default().as_bytes(),
                            &p,
                        )
                        .is_ok()
                })
            })
            .unwrap_or(false);
        if !valid {
            let count = s
                .meta("login_failures")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0)
                + 1;
            let _ = s.set_meta("login_failures", &count.to_string());
            if count >= 5 {
                let _ = s.set_meta(
                    "login_block_until",
                    &(chrono::Utc::now().timestamp() + 60).to_string(),
                );
                let _ = s.set_meta("login_failures", "0");
            }
            return error(StatusCode::UNAUTHORIZED, "密码错误或管理员未初始化".into());
        }
        let _ = s.set_meta("login_failures", "0");
        let token = uuid::Uuid::new_v4().to_string();
        let key = format!("session:{}", hex::encode(Sha256::digest(token.as_bytes())));
        let _ = s.set_meta(
            &key,
            &(chrono::Utc::now().timestamp() + 8 * 3600).to_string(),
        );
        return (
            [(
                axum::http::header::SET_COOKIE,
                format!(
                    "pqs_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=28800{}",
                    if s.meta("secure_cookie").as_deref() == Some("true") {
                        "; Secure"
                    } else {
                        ""
                    }
                ),
            )],
            Json(json!({"ok":true})),
        )
            .into_response();
    }
    if !authorized(&s, &headers) {
        return error(StatusCode::UNAUTHORIZED, "请先登录".into());
    }
    if path == "auth/logout" && method == Method::POST {
        if let Some(token) = headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                v.split(';')
                    .find_map(|v| v.trim().strip_prefix("pqs_session="))
            })
        {
            let _ = s.set_meta(
                &format!("session:{}", hex::encode(Sha256::digest(token.as_bytes()))),
                "0",
            );
        }
        return (
            [(
                axum::http::header::SET_COOKIE,
                "pqs_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
            )],
            Json(json!({"ok":true})),
        )
            .into_response();
    }
    match dispatch(s, path, &method, body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

pub async fn dispatch(s: AppState, path: &str, method: &Method, body: Value) -> Result<Value> {
    let parts = path.split('/').collect::<Vec<_>>();
    if method == Method::GET && path == "overview" {
        crate::projects::sync_status(&s).await?;
    }
    match (method.as_str(), parts.as_slice()) {
        ("GET", ["overview"]) => Ok(
            json!({"platform":std::env::consts::OS,"arch":std::env::consts::ARCH,"mode":if s.server{"server"}else{"desktop"},"version":env!("CARGO_PKG_VERSION"),"data_dir":s.root,"projects":s.list::<Project>("project")?,"tasks":s.list::<Task>("task")?.into_iter().map(|mut task|{task.log.clear();task}).collect::<Vec<_>>(),"runtimes":crate::runtime::discover(&s).await?,"jobs":s.list::<Job>("job")?,"certificates":s.list::<Certificate>("certificate")?}),
        ),
        ("GET", ["projects"]) => Ok(json!(s.list::<Project>("project")?)),
        ("POST", ["projects", "import"]) => {
            let path = vstr(&body, "path")?;
            if s.server {
                let allowed = std::env::var("PQS_PROJECT_ROOT")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| dirs::home_dir().unwrap_or_else(|| "/srv".into()));
                anyhow::ensure!(
                    std::path::Path::new(path)
                        .canonicalize()?
                        .starts_with(allowed.canonicalize()?),
                    "服务器项目必须在授权项目目录内"
                );
            }
            {
                let mut p = crate::detect::import(&s, path)?;
                p.production = s.server;
                s.put("project", &p.id, &p)?;
                Ok(json!(p))
            }
        }
        ("POST", ["projects", id, "detect"]) => {
            let raw = s.get::<Value>("project", id)?;
            let old = s.get::<Project>("project", id)?;
            anyhow::ensure!(
                !["running", "app_error"].contains(&old.status.as_str())
                    && !s.operations.lock().await.contains(&format!("project:{id}")),
                "请先停止项目，再重新检测"
            );
            let mut fresh = crate::detect::scan(std::path::Path::new(&old.path))?;
            let initial_sql = fresh.database_init_file.clone();
            let frontend = fresh.frontend_path.clone();
            let node = fresh.node.clone();
            let proxy = fresh.frontend_proxy.clone();
            let script = fresh.frontend_script.clone();
            let mysql = fresh.needs_mysql;
            if old.manual {
                fresh = Project {
                    detected: fresh.detected,
                    workspace_root: fresh.workspace_root,
                    ..old.clone()
                };
            } else {
                fresh.id = old.id.clone();
                fresh.port = old.port;
                fresh.db_port = old.db_port;
                fresh.redis_port = old.redis_port;
                fresh.frontend_port = old.frontend_port;
            }
            if raw.get("frontend_path").is_none() || old.layout_version < 2 {
                fresh.frontend_path = frontend;
                fresh.node = node;
                fresh.frontend_proxy = proxy;
                fresh.frontend_script = script;
                let projects = s.list::<Project>("project")?;
                fresh.frontend_port = (5173..65000)
                    .find(|port| {
                        !projects.iter().any(|p| {
                            p.id != old.id
                                && [p.port, p.db_port, p.redis_port, p.frontend_port].contains(port)
                        }) && std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()
                    })
                    .context("没有可用前端端口")?;
                if old.detected["env_exists"] == false
                    && fresh.detected["env_exists"] == false
                    && old.database_mode != "external"
                {
                    fresh.needs_mysql = mysql;
                }
            }
            if raw.get("database_init_file").is_none() || old.layout_version < 2 {
                fresh.database_init_file = initial_sql;
            }
            fresh.layout_version = 2;
            fresh.rewrite_rules = old.rewrite_rules;
            fresh.deprecation_compatibility = old.deprecation_compatibility;
            s.put("project", &fresh.id, &fresh)?;
            Ok(json!(fresh))
        }
        ("PUT", ["projects", id]) => {
            anyhow::ensure!(
                !s.operations.lock().await.contains(&format!("project:{id}")),
                "项目操作正在执行，请稍后修改"
            );
            let old = s.get::<Project>("project", id)?;
            anyhow::ensure!(
                old.status != "running" && old.status != "app_error",
                "请先停止项目再修改设置"
            );
            let mut p: Project = serde_json::from_value(body)?;
            anyhow::ensure!(p.id == *id && p.path == old.path, "不能改变项目标识或目录");
            crate::detect::validate(&p)?;
            crate::rewrite::validate(&p)?;
            p.status = "stopped".into();
            p.manual = true;
            if p.rewrite_rules != old.rewrite_rules {
                s.set_meta(
                    &format!("rewrite-backup:{id}"),
                    &json!(old.rewrite_rules).to_string(),
                )?;
            }
            if p.needs_mysql && p.database_mode == "external" {
                let c = DbConnection {
                    id: p.id.clone(),
                    name: format!("{} · 现有数据库", p.name),
                    host: p.db_host.clone(),
                    port: p.db_port,
                    username: p.db_user.clone(),
                    database: p.database.clone(),
                    tls: false,
                };
                s.put("connection", id, &c)?;
            }
            s.put("project", id, &p)?;
            Ok(json!(p))
        }
        ("DELETE", ["projects", id]) => {
            anyhow::ensure!(
                !s.operations.lock().await.contains(&format!("project:{id}")),
                "项目操作正在执行，请稍后移除"
            );
            crate::projects::stop(&s, id).await?;
            s.delete("project", id)?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["projects", id, "plan"]) => {
            let p = s.get("project", id)?;
            crate::projects::plan(&s, &p).await
        }
        ("POST", ["projects", id, "start"]) => {
            let _service_guard = s.installation.lock().await;
            let p = s.get::<Project>("project", id)?;
            anyhow::ensure!(
                p.status != "running" && p.status != "app_error",
                "项目已经运行"
            );
            let plan = crate::projects::plan(&s, &p).await?;
            anyhow::ensure!(
                (body["direct"] == true
                    && plan["requires_install"] == false
                    && plan["blocked"].is_null())
                    || body["approval"] == plan["approval"],
                "环境或设置已变化，请重新检查并确认安装方案"
            );
            let key = format!("project:{id}");
            anyhow::ensure!(
                s.operations.lock().await.insert(key.clone()),
                "项目操作正在执行"
            );
            let t = s.task(&format!("启动 {}", p.name), "start")?;
            let task = t.id.clone();
            s.set_meta(
                &format!("install-allowed:{task}"),
                if plan["requires_install"] == true {
                    "true"
                } else {
                    "false"
                },
            )?;
            let id = id.to_string();
            let st = s.clone();
            s.set_meta(&format!("task-operation:{}", t.id), &key)?;
            let handle = tokio::spawn(async move {
                let r = crate::projects::start(&st, &id, &task).await;
                st.finish(&task, &r);
                st.operations.lock().await.remove(&key);
            });
            s.abort_handles
                .lock()
                .unwrap()
                .insert(t.id.clone(), handle.abort_handle());
            Ok(json!(t))
        }
        ("POST", ["projects", id, "stop"]) => {
            anyhow::ensure!(
                !s.operations.lock().await.contains(&format!("project:{id}")),
                "启动准备正在执行，请等待其结束再停止"
            );
            crate::projects::stop(&s, id).await?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["projects", id, "logs", kind]) => {
            Ok(json!({"log":crate::projects::logs(&s,id,kind)?}))
        }
        ("GET", ["rewrite-templates"]) => Ok(crate::rewrite::templates()),
        ("PUT", ["projects", id, "rewrite"]) => crate::rewrite::save(&s, id, &body).await,
        ("POST", ["projects", id, "rewrite-rollback"]) => {
            let raw = s
                .meta(&format!("rewrite-backup:{id}"))
                .context("暂无伪静态备份")?;
            let rules: Value = serde_json::from_str(&raw)?;
            crate::rewrite::save(&s, id, &json!({"rules":rules})).await
        }
        ("POST", ["projects", id, "rewrite-check"]) => crate::rewrite::check(&s, id, &body).await,
        ("GET", ["services"]) => crate::services::list(&s).await,
        ("POST", ["runtimes", id, "service"]) => crate::services::create(&s, id).await,
        ("POST", ["services", id, operation])
            if ["start", "stop", "restart", "reload"].contains(operation) =>
        {
            crate::services::operate(&s, id, operation, &body).await
        }
        ("POST", ["services", id, "config-rollback"]) => crate::services::rollback(&s, id).await,
        ("GET", ["services", id, "credentials"]) => crate::credentials::info(&s, id),
        ("PUT", ["services", id, "credentials"]) => crate::credentials::set(&s, id, &body).await,
        ("GET", ["services", id, "config"]) => crate::services::config(&s, id).await,
        ("PUT", ["services", id, "config"]) => crate::services::save_config(&s, id, &body).await,
        ("GET", ["services", id, "logs"]) => crate::services::logs(&s, id),
        ("GET", ["catalog"]) => Ok(crate::runtime::catalog()),
        ("GET", ["runtimes"]) => Ok(json!(crate::runtime::discover(&s).await?)),
        ("POST", ["runtimes", "register"]) => Ok(json!(
            crate::runtime::register(&s, vstr(&body, "component")?, vstr(&body, "bin")?).await?
        )),
        ("POST", ["runtimes", "install"]) => {
            anyhow::ensure!(body["confirmed"] == true, "请确认安装");
            let c = vstr(&body, "component")?.to_string();
            let v = vstr(&body, "version")?.to_string();
            let t = s.task(&format!("安装 {c} {v}"), "install")?;
            let task = t.id.clone();
            let st = s.clone();
            let handle = tokio::spawn(async move {
                let r = crate::runtime::install(&st, &task, &c, &v)
                    .await
                    .map(|_| ());
                st.finish(&task, &r);
            });
            s.abort_handles
                .lock()
                .unwrap()
                .insert(t.id.clone(), handle.abort_handle());
            Ok(json!(t))
        }
        ("POST", ["runtimes", id, "config-rollback"]) => {
            crate::runtime_admin::rollback_config(&s, id).await
        }
        ("GET", ["runtimes", id, "config"]) => crate::runtime_admin::config(&s, id).await,
        ("PUT", ["runtimes", id, "config"]) => {
            crate::runtime_admin::save_config(&s, id, &body).await
        }
        ("GET", ["runtimes", id, "extensions"]) => crate::runtime_admin::extensions(&s, id).await,
        ("POST", ["runtimes", id, "extensions"]) => {
            anyhow::ensure!(body["confirmed"] == true, "请确认安装扩展");
            let name = vstr(&body, "name")?.to_string();
            let id = id.to_string();
            let t = s.task(&format!("安装 PHP 扩展 {name}"), "extension")?;
            let task = t.id.clone();
            let st = s.clone();
            let handle = tokio::spawn(async move {
                let result = crate::runtime_admin::install_extension(&st, &id, &name, &task).await;
                st.finish(&task, &result);
            });
            s.abort_handles
                .lock()
                .unwrap()
                .insert(t.id.clone(), handle.abort_handle());
            Ok(json!(t))
        }
        ("GET", ["runtimes", id, "uninstall"]) => crate::runtime_admin::uninstall_plan(&s, id),
        ("DELETE", ["runtimes", id]) => crate::runtime_admin::uninstall(&s, id, &body).await,
        ("GET", ["tasks"]) => Ok(json!(s.list::<Task>("task")?)),
        ("GET", ["tasks", id]) => {
            let t = s.get::<Task>("task", id)?;
            let output = crate::projects::tail(&s.root.join("logs").join(format!("{id}.log")))?;
            Ok(json!({"task":t,"output":output}))
        }
        ("POST", ["tasks", id, "cancel"]) => {
            let mut t = s.get::<Task>("task", id)?;
            anyhow::ensure!(t.status == "running", "任务已结束");
            if let Some(h) = s.abort_handles.lock().unwrap().remove(*id) {
                h.abort();
            }
            if let Some(key) = s.meta(&format!("task-operation:{id}")) {
                s.operations.lock().await.remove(&key);
            }
            t.status = "cancelled".into();
            t.finished_at = Some(chrono::Utc::now().to_rfc3339());
            s.put("task", id, &t)?;
            Ok(json!(t))
        }
        ("GET", ["jobs"]) => Ok(json!(s.list::<Job>("job")?)),
        ("POST", ["jobs"]) => Ok(json!(crate::jobs::save(&s, serde_json::from_value(body)?)?)),
        ("DELETE", ["jobs", id]) => {
            anyhow::ensure!(
                !s.operations.lock().await.contains(&format!("job:{id}")),
                "任务正在执行"
            );
            s.delete("job", id)?;
            Ok(json!({"ok":true}))
        }
        ("POST", ["jobs", id, "run"]) => Ok(json!(crate::jobs::launch(s.clone(), id.to_string())?)),
        ("GET", ["connections"]) => Ok(json!(s.list::<DbConnection>("connection")?)),
        ("POST", ["connections"]) => {
            let mut c: DbConnection = serde_json::from_value(body.clone())?;
            if c.id.is_empty() {
                c.id = uuid::Uuid::new_v4().to_string();
            }
            anyhow::ensure!(!c.host.contains(['\n', '\0']) && c.port > 0, "连接参数错误");
            if let Some(p) = body["password"].as_str() {
                s.store_secret(&format!("db:{}", c.id), p)?;
            }
            s.put("connection", &c.id, &c)?;
            Ok(json!(c))
        }
        ("POST", ["connections", id, "query"]) => {
            crate::database::query(&s, id, vstr(&body, "sql")?).await
        }
        ("POST", ["connections", id, "table"]) => {
            crate::database::table_action(&s, id, &body).await
        }
        ("POST", ["connections", id, "database"]) => {
            crate::database::create_database(&s, id, vstr(&body, "name")?).await
        }
        ("DELETE", ["connections", id]) => {
            s.delete("connection", id)?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["certificates"]) => Ok(json!(s.list::<Certificate>("certificate")?)),
        ("POST", ["projects", id, "certificate"]) => {
            anyhow::ensure!(body["confirmed"] == true, "请确认 CA 条款、签发和续期方案");
            let p = s.get::<Project>("project", id)?;
            let t = s.task(&format!("{} · 申请 SSL", p.name), "ssl")?;
            let st = s.clone();
            let task = t.id.clone();
            let handle = tokio::spawn(async move {
                let r = crate::ssl::issue(&st, &p, &task, false).await;
                st.finish(&task, &r);
            });
            s.abort_handles
                .lock()
                .unwrap()
                .insert(t.id.clone(), handle.abort_handle());
            Ok(json!(t))
        }
        ("POST", ["settings", "zerossl"]) => {
            let kid = vstr(&body, "kid")?;
            let hmac = vstr(&body, "hmac")?;
            anyhow::ensure!(
                !kid.is_empty() && !hmac.is_empty() && kid.len() < 4096 && hmac.len() < 4096,
                "EAB 凭据为空或过长"
            );
            s.store_secret("zerossl-kid", kid)?;
            s.store_secret("zerossl-hmac", hmac)?;
            Ok(json!({"ok":true}))
        }
        ("GET", ["settings"]) => Ok(
            json!({"data_dir":s.root,"platform":std::env::consts::OS,"arch":std::env::consts::ARCH,"project_root":std::env::var("PQS_PROJECT_ROOT").unwrap_or_default(),"mode":if s.server{"server"}else{"desktop"},"version":env!("CARGO_PKG_VERSION")}),
        ),
        _ => anyhow::bail!("未找到操作：{method} {path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;
    #[tokio::test]
    async fn legacy_redetect_preserves_version_and_fills_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let backend = root.join("backend");
        let front = root.join("admin");
        std::fs::create_dir_all(backend.join("public")).unwrap();
        std::fs::create_dir_all(&front).unwrap();
        std::fs::write(backend.join("public/index.php"), "<?php").unwrap();
        std::fs::write(
            backend.join("composer.json"),
            r#"{"require":{"php":">=8.2","topthink/framework":"^8"}}"#,
        )
        .unwrap();
        std::fs::write(
            backend.join(".example.env"),
            "DB_TYPE=mysql\nDB_NAME=ruoyi\n",
        )
        .unwrap();
        std::fs::write(
            front.join("package.json"),
            r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^7"}}"#,
        )
        .unwrap();
        let state = crate::state::Inner::open(temp.path().join("data"), false).unwrap();
        let mut old = crate::detect::scan(&backend).unwrap();
        old.id = "legacy".into();
        old.php = "8.2".into();
        old.manual = true;
        old.needs_mysql = false;
        let mut json = serde_json::to_value(old).unwrap();
        for key in [
            "workspace_root",
            "frontend_path",
            "frontend_port",
            "frontend_script",
            "frontend_proxy",
            "node",
            "database_init_file",
        ] {
            json.as_object_mut().unwrap().remove(key);
        }
        state.put("project", "legacy", &json).unwrap();
        drop(state);
        let state = crate::state::Inner::open(temp.path().join("data"), false).unwrap();
        assert_eq!(
            state
                .get::<Project>("project", "legacy")
                .unwrap()
                .layout_version,
            1
        );
        let result = dispatch(state, "projects/legacy/detect", &Method::POST, json!({}))
            .await
            .unwrap();
        assert_eq!(result["php"], "8.2");
        assert_eq!(result["needs_mysql"], true);
        assert_eq!(
            result["frontend_path"],
            front.canonicalize().unwrap().to_string_lossy().as_ref()
        );
        assert!(!result["workspace_root"].as_str().unwrap().is_empty());
    }
    #[tokio::test]
    async fn api_requires_auth() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(d.path().into(), false).unwrap();
        let app = router(s, d.path().into());
        let r = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/projects")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
    }
    #[tokio::test]
    async fn approval_required() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(d.path().join("data"), false).unwrap();
        let p = crate::detect::import(&s, &d.path().to_string_lossy()).unwrap();
        let r = dispatch(
            s,
            &format!("projects/{}/start", p.id),
            &Method::POST,
            json!({"approval":"wrong"}),
        )
        .await;
        assert!(r.is_err());
    }
    #[test]
    fn secrets_encrypted() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(d.path().into(), false).unwrap();
        s.store_secret("test", "super-secret-value").unwrap();
        assert_eq!(s.secret("test").unwrap(), "super-secret-value");
        let db = std::fs::read(d.path().join("app.sqlite-wal")).unwrap();
        assert!(!db.windows(18).any(|v| v == b"super-secret-value"));
    }
    #[test]
    fn single_instance() {
        let d = tempfile::tempdir().unwrap();
        let first = crate::state::Inner::open(d.path().into(), false).unwrap();
        assert!(crate::state::Inner::open(d.path().into(), false).is_err());
        drop(first);
        assert!(crate::state::Inner::open(d.path().into(), false).is_ok());
    }
    #[tokio::test]
    async fn cross_origin_rejected() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(d.path().into(), false).unwrap();
        let token = s.local_token.clone();
        let r = router(s, d.path().into())
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/projects/import")
                    .header("host", "localhost:7390")
                    .header("origin", "https://attacker.example")
                    .header("authorization", format!("Bearer {token}"))
                    .body(axum::body::Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
    }
    #[tokio::test]
    async fn logout_invalidates_session() {
        let d = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(d.path().into(), true).unwrap();
        initialize_admin(&s, "only-a-test-password").unwrap();
        let app = router(s, d.path().into());
        let login = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .body(axum::body::Body::from(
                        r#"{"password":"only-a-test-password"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), 200);
        let cookie = login
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let request = || {
            axum::http::Request::builder()
                .uri("/api/projects")
                .header("cookie", &cookie)
                .body(axum::body::Body::empty())
                .unwrap()
        };
        assert_eq!(app.clone().oneshot(request()).await.unwrap().status(), 200);
        let logout = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header("cookie", &cookie)
                    .body(axum::body::Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logout.status(), 200);
        assert_eq!(app.oneshot(request()).await.unwrap().status(), 401);
    }
}
