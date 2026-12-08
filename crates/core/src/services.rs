//! Owned service instances. Launch descriptions are captured from project processes so
//! service operations never discover and terminate arbitrary system processes.
use crate::{
    models::{Project, Runtime},
    state::{private_file, OwnedProcess, State},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    pub bin: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub log: PathBuf,
    pub env: Vec<(String, String)>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    pub runtime_id: String,
    pub component: String,
    pub name: String,
    pub project_id: String,
    pub owner: String,
    pub port: u16,
    pub config: PathBuf,
    pub launch: Launch,
}
fn component(bin: &str) -> Option<&'static str> {
    let name = Path::new(bin).file_name()?.to_string_lossy().to_lowercase();
    if name.contains("php-fpm") || name.contains("php-cgi") {
        Some("php")
    } else if name.contains("nginx") {
        Some("nginx")
    } else if name.contains("mysqld") {
        Some("mysql")
    } else if name.contains("redis-server") {
        Some("redis")
    } else {
        None
    }
}
pub fn capture(s: &State, p: &Project, children: &[OwnedProcess]) -> Result<()> {
    for child in children {
        let Some(launch) = &child.launch else {
            continue;
        };
        let Some(c) = component(&launch.bin) else {
            continue;
        };
        let Some(runtime_id) = s.meta(&format!("runtime:{}:{c}", p.id)) else {
            continue;
        };
        let dir = s.root.join("instances").join(&p.id);
        let config = dir.join(match c {
            "php" => "php-fpm.conf",
            "nginx" => "nginx.conf",
            "mysql" => "mysql.cnf",
            _ => "redis.conf",
        });
        let svc = Service {
            id: format!("{}-{c}", p.id),
            runtime_id,
            component: c.into(),
            name: p.name.clone(),
            project_id: p.id.clone(),
            owner: p.id.clone(),
            port: match c {
                "nginx" => p.port,
                "mysql" => p.db_port,
                "redis" => p.redis_port,
                _ => s
                    .meta(&format!("upstream:{}", p.id))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            },
            config,
            launch: launch.clone(),
        };
        s.put("service", &svc.id, &svc)?;
    }
    Ok(())
}
fn process_index(children: &[OwnedProcess], svc: &Service) -> Option<usize> {
    children.iter().position(|c| {
        c.launch
            .as_ref()
            .is_some_and(|l| l.bin == svc.launch.bin && l.args == svc.launch.args)
    })
}
pub async fn running(s: &State, svc: &Service) -> bool {
    let mut all = s.children.lock().await;
    all.get_mut(&svc.owner)
        .and_then(|v| process_index(v, svc).map(|i| &mut v[i]))
        .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
}
pub async fn list(s: &State) -> Result<Value> {
    let mut out = vec![];
    for svc in s.list::<Service>("service")? {
        if s.get::<Runtime>("runtime", &svc.runtime_id).is_err() {
            continue;
        }
        let active = running(s, &svc).await;
        let healthy = active
            && tokio::net::TcpStream::connect(("127.0.0.1", svc.port))
                .await
                .is_ok();
        let mut v = json!(svc);
        v["status"] = json!(if healthy {
            "running"
        } else if active {
            "error"
        } else {
            "stopped"
        });
        v["pending"] =
            json!(s.meta(&format!("config-pending:{}", svc.id)).as_deref() == Some("true"));
        out.push(v);
    } // Do not expose launch environment or command lines through overview.
    for v in &mut out {
        v.as_object_mut().unwrap().remove("launch");
    }
    Ok(json!(out))
}
pub async fn ensure_unused(s: &State, id: &str) -> Result<()> {
    for svc in s
        .list::<Service>("service")?
        .iter()
        .filter(|svc| svc.runtime_id == id)
    {
        anyhow::ensure!(
            !running(s, svc).await,
            "运行环境仍有服务实例运行，请先停止：{}",
            svc.name
        );
    }
    Ok(())
}
pub async fn stop_owned(s: &State, owner: &str) -> Result<()> {
    let mut all = s.children.lock().await;
    if let Some(children) = all.get_mut(owner) {
        for c in children {
            shutdown(c).await?;
        }
    }
    all.remove(owner);
    Ok(())
}
async fn shutdown(c: &mut OwnedProcess) -> Result<()> {
    if c.try_wait()?.is_some() {
        return Ok(());
    }
    #[cfg(unix)]
    if let Some(pid) = c.id() {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }
    #[cfg(windows)]
    {
        // Windows service executables do not share a portable graceful signal.
        anyhow::bail!("此 Windows 进程不支持通用安全停止，请通过项目停止或其服务管理器操作");
    }
    #[cfg(unix)]
    {
        tokio::time::timeout(std::time::Duration::from_secs(30), c.wait())
            .await
            .context("服务正常关闭超时，未强制终止；请查看日志")??;
    }
    Ok(())
}
pub async fn create(s: &State, id: &str) -> Result<Value> {
    let _guard = s.installation.lock().await;
    let r = s.get::<Runtime>("runtime", id)?;
    anyhow::ensure!(
        ["php", "nginx", "mysql", "redis"].contains(&r.component.as_str()),
        "此组件不是常驻服务"
    );
    let sid = format!("standalone-{id}");
    if let Ok(svc) = s.get::<Service>("service", &sid) {
        return Ok(json!(svc));
    }
    let dir = s.root.join("services").join(&sid);
    std::fs::create_dir_all(&dir)?;
    let config_dir = dir.to_string_lossy().replace('\\', "/");
    let port = crate::projects::available_port()?;
    let c = r.component.as_str();
    let mut launch = Launch {
        bin: r.bin.clone(),
        args: vec![],
        cwd: dir.clone(),
        log: dir.join(format!("{c}.log")),
        env: vec![],
    };
    let path = dir.join(match c {
        "php" => "php-fpm.conf",
        "nginx" => "nginx.conf",
        "mysql" => "mysql.cnf",
        _ => "redis.conf",
    });
    match c {
        "nginx" => {
            std::fs::create_dir_all(dir.join("www"))?;
            // Windows 版 Nginx 不会递归创建临时目录，父目录缺失会让配置校验失败。
            for temp in [
                "client_temp",
                "temp/proxy_temp",
                "temp/uwsgi_temp",
                "temp/scgi_temp",
            ] {
                std::fs::create_dir_all(dir.join(temp))?;
            }
            private_file(
                &dir.join("www/index.html"),
                "<!doctype html><meta charset=\"utf-8\"><title>Nginx</title><h1>Nginx 已启动</h1>"
                    .as_bytes(),
            )?;
            private_file(&path,format!("worker_processes 1;\npid \"{}/nginx.pid\";\nerror_log \"{}/nginx-error.log\";\nevents {{ worker_connections 512; }}\nhttp {{\n access_log \"{}/nginx-access.log\";\n client_body_temp_path \"{}/client_temp\";\n server {{ listen 127.0.0.1:{port}; root \"{}/www\"; index index.html; }}\n}}\n",config_dir,config_dir,config_dir,config_dir,config_dir).as_bytes())?;
            launch.args = vec![
                "-p".into(),
                format!("{}/", dir.display()),
                "-c".into(),
                path.to_string_lossy().into(),
                "-g".into(),
                "daemon off;".into(),
            ];
        }
        "redis" => {
            std::fs::create_dir_all(dir.join("data"))?;
            // Redis 的 Windows 兼容构建按 POSIX 规则解析路径，进程工作目录已设为实例目录，
            // 因此配置只写相对路径，避免盘符被当成相对路径拼接。
            private_file(
                &path,
                format!("bind 127.0.0.1\nprotected-mode yes\nport {port}\ndir \"data\"\n").as_bytes(),
            )?;
            launch.args = vec!["redis.conf".into()];
        }
        "mysql" => {
            private_file(&path, b"[mysqld]\n")?;
            launch.args = vec![
                format!("--defaults-file={}", path.display()),
                format!("--datadir={}", dir.join("data").display()),
                "--bind-address=127.0.0.1".into(),
                format!("--port={port}"),
                format!(
                    "--socket={}",
                    s.root
                        .join(format!(
                            "svc-{}.sock",
                            &uuid::Uuid::new_v4().simple().to_string()[..8]
                        ))
                        .display()
                ),
            ];
            if crate::detect::version_tuple(&r.version) >= (8, 0, 0) {
                launch.args.push("--loose-mysqlx=OFF".into());
            }
        }
        "php" => {
            let bin = Path::new(&r.bin);
            let prefix = bin
                .parent()
                .and_then(Path::parent)
                .context("PHP 路径无效")?;
            let fpm = prefix.join("sbin/php-fpm");
            let cgi = bin.parent().unwrap().join(if cfg!(windows) {
                "php-cgi.exe"
            } else {
                "php-cgi"
            });
            if fpm.is_file() {
                launch.bin = fpm.to_string_lossy().into();
                private_file(&path,format!("[global]\ndaemonize = no\nerror_log = \"{}\"\n[project]\nlisten = 127.0.0.1:{port}\npm = ondemand\npm.max_children = 4\npm.process_idle_timeout = 10s\n",launch.log.display()).as_bytes())?;
                launch.args = vec![
                    "--nodaemonize".into(),
                    "--fpm-config".into(),
                    path.to_string_lossy().into(),
                ];
            } else {
                anyhow::ensure!(
                    cgi.is_file(),
                    "PHP 环境仅有 CLI，没有可启动的 FPM / FastCGI"
                );
                launch.bin = cgi.to_string_lossy().into();
                launch.args = vec!["-b".into(), format!("127.0.0.1:{port}")];
            }
        }
        _ => unreachable!(),
    }
    let svc = Service {
        id: sid.clone(),
        runtime_id: id.into(),
        component: c.into(),
        name: format!("独立 {} 实例", r.component),
        project_id: String::new(),
        owner: format!("service:{sid}"),
        port,
        config: path,
        launch,
    };
    s.put("service", &sid, &svc)?;
    Ok(json!(svc))
}
async fn shutdown_instance(s: &State, svc: &Service, child: &mut OwnedProcess) -> Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    match svc.component.as_str() {
        "nginx" => {
            let out = tokio::process::Command::new(&svc.launch.bin)
                .args(["-s", "quit", "-p"])
                .arg(format!("{}/", svc.launch.cwd.display()))
                .arg("-c")
                .arg(&svc.config)
                .kill_on_drop(true)
                .output()
                .await?;
            anyhow::ensure!(
                out.status.success(),
                "Nginx 正常停止失败：{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        "mysql" => {
            let owner = if svc.project_id.is_empty() {
                &svc.id
            } else {
                &svc.project_id
            };
            let password = s.secret(&format!("mysql-admin:{owner}"))?;
            let options = sqlx::mysql::MySqlConnectOptions::new()
                .host("127.0.0.1")
                .port(svc.port)
                .username("root")
                .password(&password);
            let pool = sqlx::mysql::MySqlPoolOptions::new()
                .max_connections(1)
                .acquire_timeout(std::time::Duration::from_secs(10))
                .connect_with(options)
                .await?;
            sqlx::raw_sql("SHUTDOWN")
                .execute(&pool)
                .await
                .context("MySQL 正常关闭命令失败")?;
            pool.close().await;
        }
        "redis" => {
            let password = crate::credentials::redis_password(svc)?;
            let mut client = crate::credentials::Redis::connect(svc.port, &password).await?;
            client.command(&["SHUTDOWN", "SAVE"]).await?;
        }
        _ => {
            return shutdown(child).await;
        }
    }
    tokio::time::timeout(std::time::Duration::from_secs(30), child.wait())
        .await
        .context("正常关闭超时，服务仍在运行，未强制终止")??;
    Ok(())
}

async fn check_config(svc: &Service) -> Result<()> {
    let mut cmd = tokio::process::Command::new(&svc.launch.bin);
    match svc.component.as_str() {
        "nginx" => {
            cmd.args(["-t", "-p"])
                .arg(format!("{}/", svc.launch.cwd.display()))
                .arg("-c")
                .arg(&svc.config);
        }
        "php" if svc.launch.bin.contains("fpm") => {
            cmd.arg("-t").arg("--fpm-config").arg(&svc.config);
        }
        "mysql" => {
            let version = tokio::process::Command::new(&svc.launch.bin)
                .arg("--version")
                .kill_on_drop(true)
                .output()
                .await?;
            let version = crate::runtime::parse_version(&String::from_utf8_lossy(&version.stdout))
                .unwrap_or_default();
            let cache = svc.launch.cwd.join("config-check");
            std::fs::create_dir_all(&cache)?;
            cmd.arg(format!("--defaults-file={}", svc.config.display()))
                .arg(format!("--datadir={}", cache.display()));
            if crate::detect::version_tuple(&version) >= (8, 0, 16) {
                cmd.arg("--validate-config");
            } else {
                cmd.args(["--verbose", "--help"]);
            }
        }
        _ => return Ok(()),
    };
    let output = cmd
        .current_dir(&svc.launch.cwd)
        .kill_on_drop(true)
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "配置校验失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
pub async fn operate(s: &State, id: &str, op: &str, body: &Value) -> Result<Value> {
    let svc = s.get::<Service>("service", id)?;
    let key = format!("service:{id}");
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目或服务操作正在执行，请稍后重试"
    );
    s.operations.lock().await.insert(key.clone());
    let mut result = operate_inner(s, &svc, op, body).await;
    if result.is_err()
        && op == "restart"
        && svc.config.with_extension("pqs-backup").is_file()
        && s.meta(&format!("config-pending:{}", svc.id)).as_deref() == Some("true")
    {
        let cause = format!("{:#}", result.as_ref().unwrap_err());
        if rollback_file(s, &svc).is_ok() {
            let recovery = operate_inner(s, &svc, "start", &json!({"confirmed":true})).await;
            result = Err(anyhow::anyhow!(
                "应用失败，已恢复配置；原服务恢复{}。{}",
                if recovery.is_ok() {
                    "成功"
                } else {
                    "失败，请查看日志"
                },
                cause
            ));
        }
    }
    s.operations.lock().await.remove(&key);
    result
}
async fn operate_inner(s: &State, svc: &Service, op: &str, body: &Value) -> Result<Value> {
    anyhow::ensure!(
        ["start", "stop", "restart", "reload"].contains(&op),
        "服务操作无效"
    );
    let active = running(s, svc).await;
    if active && ["stop", "restart"].contains(&op) && !svc.project_id.is_empty() {
        anyhow::ensure!(
            body["confirmed"] == true,
            "此操作影响项目 {}，请确认",
            svc.name
        );
    }
    if op == "reload" {
        anyhow::ensure!(
            svc.component == "nginx" && active,
            "只有运行中的 Nginx 支持此重载操作"
        );
        check_config(svc).await?;
        let output = tokio::process::Command::new(&svc.launch.bin)
            .args(["-s", "reload", "-p"])
            .arg(format!("{}/", svc.launch.cwd.display()))
            .arg("-c")
            .arg(&svc.config)
            .kill_on_drop(true)
            .output()
            .await?;
        anyhow::ensure!(
            output.status.success(),
            "Nginx 重载失败：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        s.set_meta(&format!("config-pending:{}", svc.id), "false")?;
        return Ok(json!({"ok":true,"message":"配置已重载"}));
    }
    if active && ["stop", "restart"].contains(&op) {
        let mut all = s.children.lock().await;
        if let Some(v) = all.get_mut(&svc.owner) {
            if let Some(i) = process_index(v, svc) {
                shutdown_instance(s, svc, &mut v[i]).await?;
                v.remove(i);
            }
        }
    }
    if ["start", "restart"].contains(&op) && (!active || op == "restart") {
        check_config(svc).await?;
        anyhow::ensure!(
            std::net::TcpListener::bind(("127.0.0.1", svc.port)).is_ok(),
            "实例端口 {} 已占用",
            svc.port
        );
        if svc.component == "mysql" && svc.project_id.is_empty() {
            let data = svc.launch.cwd.join("data");
            if !data.join("mysql").exists() {
                std::fs::create_dir_all(&data)?;
                let out = tokio::process::Command::new(&svc.launch.bin)
                    .arg("--no-defaults")
                    .arg("--initialize-insecure")
                    .arg(format!("--datadir={}", data.display()))
                    .kill_on_drop(true)
                    .output()
                    .await?;
                anyhow::ensure!(
                    out.status.success(),
                    "数据库初始化失败：{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
        let l = &svc.launch;
        let mut child =
            crate::projects::child_with_env(&l.bin, &l.args, &l.cwd, &l.log, &l.env).await?;
        if let Err(e) = crate::projects::wait_port(svc.port).await {
            let _ = shutdown(&mut child).await;
            return Err(e);
        }
        if svc.component == "mysql" && svc.project_id.is_empty() {
            let p = Project {
                id: svc.id.clone(),
                name: svc.name.clone(),
                framework: "独立实例".into(),
                db_port: svc.port,
                database: "pqs_default".into(),
                db_user: "pqs_user".into(),
                ..Project::default()
            };
            if let Err(e) = crate::database::prepare_project(s, &p).await {
                let _ = shutdown(&mut child).await;
                return Err(e);
            }
        }
        s.children
            .lock()
            .await
            .entry(svc.owner.clone())
            .or_default()
            .push(child);
        s.set_meta(&format!("config-pending:{}", svc.id), "false")?;
    }
    if !svc.project_id.is_empty() {
        let mut p = s.get::<Project>("project", &svc.project_id)?;
        p.status = "app_error".into();
        let peers = s
            .list::<Service>("service")?
            .into_iter()
            .filter(|s| s.project_id == svc.project_id)
            .collect::<Vec<_>>();
        let mut healthy = op != "stop";
        for peer in peers {
            healthy &= running(s, &peer).await;
        }
        if healthy {
            p.status = "running".into();
        }
        s.put("project", &p.id, &p)?;
    }
    Ok(
        json!({"ok":true,"message":match op{"start"=>"服务已启动","stop"=>"服务已停止",_=>"服务已重启"}}),
    )
}
fn revision(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}
fn schema(svc: &Service) -> Value {
    crate::settings_schema::public_schema(if svc.component == "php" {
        "php-fpm"
    } else {
        &svc.component
    })
}
// Scan directive boundaries without interpreting text inside quotes or comments.
fn nginx_spans(text: &str, key: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut quote = 0u8;
    let mut escaped = false;
    let mut comment = false;
    let mut start = 0;
    let mut out = vec![];
    for (i, &c) in b.iter().enumerate() {
        if comment {
            if c == b'\n' {
                comment = false;
                start = i + 1;
            }
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if c == b'\\' {
            escaped = true;
            continue;
        }
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            continue;
        }
        if c == b'"' || c == b'\'' {
            quote = c;
            continue;
        }
        if c == b'#' {
            comment = true;
            continue;
        }
        if c == b';' {
            let part = &text[start..i];
            let trim = part.trim_start();
            if trim.split_whitespace().next() == Some(key) {
                out.push((start + part.len() - trim.len(), i + 1));
            }
            start = i + 1;
        } else if c == b'{' || c == b'}' {
            start = i + 1;
        }
    }
    out
}
fn parsed(svc: &Service, text: &str, key: &str) -> Option<String> {
    // Recognize standalone directives as well as directives within compact nginx blocks.
    if svc.component == "nginx" {
        return nginx_spans(text, key).last().map(|(a, b)| {
            text[a + key.len()..b - 1]
                .trim()
                .trim_matches('"')
                .to_string()
        });
    }
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with(['#', ';', '[']) {
                return None;
            }
            let pair = if svc.component == "redis" {
                line.split_once(char::is_whitespace)
            } else {
                line.split_once('=')
            };
            let (k, v) = pair?;
            (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
        })
        .last()
}
pub async fn config(s: &State, id: &str) -> Result<Value> {
    let svc = s.get::<Service>("service", id)?;
    anyhow::ensure!(
        svc.config.is_file(),
        "此实例没有可编辑的服务配置，请使用 PHP 运行环境配置"
    );
    let text = std::fs::read_to_string(&svc.config)?;
    let fields = schema(&svc);
    let mut values = json!({});
    for f in fields.as_array().unwrap() {
        let k = f["key"].as_str().unwrap();
        values[k] =
            json!(parsed(&svc, &text, k)
                .unwrap_or_else(|| f["default"].as_str().unwrap_or("").into()));
    }
    Ok(
        json!({"schema":fields,"values":values,"revision":revision(&text),"path":svc.config,"scope":svc.name,"activation":"重启实例后生效","pending":s.meta(&format!("config-pending:{id}")),"actual_source":"已保存的配置；运行值需应用后验证"}),
    )
}
fn render(svc: &Service, original: &str, values: &Value) -> Result<String> {
    let fields = schema(svc);
    let mut text = original.to_string();
    let mut http = vec![];
    for (k, v) in values.as_object().context("配置必须为对象")? {
        let f = fields
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == k.as_str())
            .context("包含不支持的配置字段")?;
        let value = crate::settings_schema::validate(f, v)?;
        if parsed(svc, original, k).as_deref() == Some(&value) {
            continue;
        }
        let directive = if svc.component == "nginx" {
            format!("{k} {value};")
        } else if svc.component == "redis" {
            if value.is_empty() {
                format!("{k} \"\"")
            } else {
                format!("{k} {value}")
            }
        } else {
            format!("{k} = {value}")
        };
        if svc.component == "nginx" {
            let spans = nginx_spans(&text, k);
            let found = !spans.is_empty();
            for (start, end) in spans.into_iter().rev() {
                text.replace_range(start..end, &directive);
            }
            if !found {
                if f["context"] == "http" {
                    http.push(directive);
                } else {
                    anyhow::bail!("主配置缺少字段 {k}，无法安全合并");
                }
            }
        } else {
            let mut found = false;
            let mut lines = vec![];
            for line in text.lines() {
                let trim = line.trim();
                let current = if svc.component == "redis" {
                    trim.split_whitespace().next()
                } else {
                    trim.split_once('=').map(|(k, _)| k.trim())
                };
                if current == Some(k.as_str()) {
                    if !found {
                        lines.push(directive.clone());
                        found = true;
                    }
                } else {
                    lines.push(line.into());
                }
            }
            if !found {
                lines.push(directive);
            }
            text = lines.join("\n") + "\n";
        }
    }
    if !http.is_empty() {
        let at = text
            .find("http {")
            .map(|i| i + 6)
            .context("配置缺少 http 上下文")?;
        text.insert_str(at, &format!("\n{}\n", http.join("\n")));
    }
    if svc.component == "php"
        && text.contains("request_slowlog_timeout")
        && !text.contains("slowlog =")
    {
        text.push_str(&format!(
            "\nslowlog = {}\n",
            svc.launch.cwd.join("php-slow.log").display()
        ));
    }
    Ok(text)
}
pub fn apply_project(s: &State, p: &Project, c: &str, path: &Path) -> Result<()> {
    let id = format!("{}-{c}", p.id);
    if let Some(raw) = s.meta(&format!("service-values:{id}")) {
        let values: Value = serde_json::from_str(&raw)?;
        let dummy = Service {
            id,
            runtime_id: String::new(),
            component: c.into(),
            name: String::new(),
            project_id: p.id.clone(),
            owner: p.id.clone(),
            port: 0,
            config: path.into(),
            launch: Launch {
                bin: String::new(),
                args: vec![],
                cwd: PathBuf::new(),
                log: PathBuf::new(),
                env: vec![],
            },
        };
        let old = std::fs::read_to_string(path)?;
        private_file(path, render(&dummy, &old, &values)?.as_bytes())?;
    }
    Ok(())
}
pub async fn save_config(s: &State, id: &str, body: &Value) -> Result<Value> {
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目或服务正在执行操作"
    );
    let svc = s.get::<Service>("service", id)?;
    let original = std::fs::read_to_string(&svc.config)?;
    anyhow::ensure!(
        body["revision"] == revision(&original),
        "配置已变化，请重新加载"
    );
    let values = &body["values"];
    let content = render(&svc, &original, values)?;
    s.set_meta(
        &format!("service-backup-values:{id}"),
        &s.meta(&format!("service-values:{id}"))
            .unwrap_or("{}".into()),
    )?;
    let backup = svc.config.with_extension("pqs-backup");
    private_file(&backup, original.as_bytes())?;
    crate::state::atomic_private_file(&svc.config, content.as_bytes())?;
    if let Err(e) = check_config(&svc).await {
        crate::state::atomic_private_file(&svc.config, original.as_bytes())?;
        return Err(e);
    }
    let mut persisted: Value = s
        .meta(&format!("service-values:{id}"))
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or(json!({}));
    for (key, value) in values.as_object().context("配置值无效")? {
        persisted[key] = value.clone();
    }
    s.set_meta(&format!("service-values:{id}"), &persisted.to_string())?;
    s.set_meta(&format!("config-pending:{id}"), "true")?;
    Ok(json!({"ok":true,"message":"配置已保存，应用后生效"}))
}
pub fn logs(s: &State, id: &str) -> Result<Value> {
    let svc = s.get::<Service>("service", id)?;
    let bytes = std::fs::read(&svc.launch.log).unwrap_or_default();
    let start = bytes.len().saturating_sub(256 * 1024);
    Ok(json!({"log":String::from_utf8_lossy(&bytes[start..])}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configuration_preserves_unknown() {
        let svc = Service {
            id: "test".into(),
            runtime_id: "r".into(),
            component: "redis".into(),
            name: "test".into(),
            project_id: String::new(),
            owner: String::new(),
            port: 1,
            config: PathBuf::new(),
            launch: Launch {
                bin: String::new(),
                args: vec![],
                cwd: PathBuf::new(),
                log: PathBuf::new(),
                env: vec![],
            },
        };
        let out = render(
            &svc,
            "# keep\nbind 127.0.0.1\ncustom yes\n",
            &json!({"maxmemory":"64M"}),
        )
        .unwrap();
        assert!(out.contains("custom yes"));
        assert!(out.contains("maxmemory 64M"));
        assert!(render(&svc, "", &json!({"maxmemory":"2M;bind 0.0.0.0"})).is_err());
    }
}

fn rollback_file(s: &State, svc: &Service) -> Result<()> {
    let mut backup =
        std::fs::read(svc.config.with_extension("pqs-backup")).context("没有可用配置备份")?;
    if svc.component == "redis" {
        let password = crate::credentials::redis_password(svc)?;
        backup =
            crate::credentials::redis_config(&String::from_utf8(backup)?, &password)?.into_bytes();
    }
    crate::state::atomic_private_file(&svc.config, &backup)?;
    let values = s
        .meta(&format!("service-backup-values:{}", svc.id))
        .unwrap_or("{}".into());
    s.set_meta(&format!("service-values:{}", svc.id), &values)?;
    s.set_meta(&format!("config-pending:{}", svc.id), "true")?;
    Ok(())
}
pub async fn rollback(s: &State, id: &str) -> Result<Value> {
    let _guard = s.installation.lock().await;
    anyhow::ensure!(s.operations.lock().await.is_empty(), "项目或服务正在操作");
    let svc = s.get::<Service>("service", id)?;
    rollback_file(s, &svc)?;
    Ok(json!({"ok":true,"message":"已恢复上次配置，应用后生效"}))
}

#[cfg(test)]
mod parser_tests {
    use super::*;
    #[test]
    fn nginx_comments_are_preserved() {
        let text =
            "# keepalive_timeout 999;\nhttp { keepalive_timeout 65s; server { listen 8080; } }";
        let spans = nginx_spans(text, "keepalive_timeout");
        assert_eq!(spans.len(), 1);
        assert_eq!(&text[spans[0].0..spans[0].1], "keepalive_timeout 65s;");
    }
}
