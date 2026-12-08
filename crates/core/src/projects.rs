use crate::{
    detect,
    models::*,
    runtime,
    state::{private_file, State},
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, process::Stdio};
use tokio::{net::TcpStream, process::Command};

fn effective_php(p: &Project) -> String {
    let legacy =
        detect::read_small(&Path::new(&p.path).join("app/modules/auth/service/CaptchaService.php"))
            .is_some_and(|code| code.contains("imagedestroy(") && code.contains("ob_start("));
    if p.deprecation_compatibility
        && p.framework == "ThinkPHP"
        && detect::version_tuple(&p.php) >= (8, 5, 0)
        && legacy
    {
        "8.4".into()
    } else {
        p.php.clone()
    }
}

/// Redis 的 Windows 兼容构建按 POSIX 规则解析命令行：带盘符的绝对路径会被当成相对路径
/// 并拼接到进程当前目录之后，导致找不到配置文件。这里统一以实例目录为工作目录，
/// 配置与数据目录只传相对路径，Windows 与 Unix 行为一致。
pub(crate) fn redis_args(port: u16) -> Vec<String> {
    vec![
        "redis.conf".into(),
        "--bind".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--dir".into(),
        "redis-data".into(),
        "--protected-mode".into(),
        "yes".into(),
    ]
}

/// 计划面板中的处理方式文案。Windows 上的 Redis 只有第三方兼容构建，必须如实标注。
pub(crate) fn install_action(component: &str, windows: bool) -> &'static str {
    if windows && component == "redis" {
        "下载安装（Windows 兼容构建）"
    } else {
        "下载安装"
    }
}

pub async fn plan(s: &State, p: &Project) -> Result<Value> {
    detect::validate(p)?;
    crate::rewrite::validate(p)?;
    crate::workspace::validate(p)?;
    let mut inspected = p.clone();
    let requested_php = p.php.clone();
    inspected.php = effective_php(p);
    let fresh = detect::scan(Path::new(&p.path))?;
    let recommended = fresh.php.clone();
    inspected.detected = fresh.detected;
    let p = &inspected;
    let installed = runtime::discover(s)
        .await?
        .into_iter()
        .filter(|r| {
            Path::new(&r.bin).is_file()
                && (r.component != "node" || runtime::node_npm_cli(Path::new(&r.bin)).is_some())
        })
        .collect::<Vec<_>>();
    let mut components = vec![("php", p.php.as_str()), ("nginx", p.nginx.as_str())];
    if p.needs_mysql && p.database_mode != "external" {
        components.push(("mysql", &p.mysql));
    }
    if p.needs_redis {
        components.push(("redis", &p.redis));
    }
    if !p.frontend_path.is_empty() {
        components.push(("node", &p.node));
    }
    if p.install_composer {
        components.push((
            "composer",
            if detect::version_tuple(&p.php) < (7, 2, 0) {
                "2.2"
            } else {
                "latest"
            },
        ));
    }
    let rows=components.iter().map(|(c,v)|{let r=installed.iter().find(|r|r.component==*c&&runtime::matches(&r.version,v));json!({"component":c,"version":v,"installed":r.is_some(),"actual":r.map(|r|&r.version),"action":if r.is_some(){"复用"}else{install_action(c,cfg!(windows))}})}).collect::<Vec<_>>();
    let mut extensions = vec![];
    let mut compatible = p.detected["php_constraints"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .all(|c| detect::satisfies(&format!("{}.99", p.php), c));
    if let Ok(php) = runtime::find(s, "php", &p.php) {
        let modules = runtime::php_extensions(&php).await?;
        extensions = p.detected["extensions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|e| !modules.contains(&e.to_ascii_lowercase()))
            .map(String::from)
            .collect();
    }
    if let Ok(php) = runtime::find(s, "php", &p.php) {
        compatible = p.detected["php_constraints"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .all(|c| detect::satisfies(&php.version, c));
    }
    let repairable = runtime::extensions_repairable(&p.php, &extensions);
    let blocked = if !compatible {
        Some(format!(
            "所选 PHP 不满足依赖版本约束，建议切换到 PHP {recommended} 后重新检查"
        ))
    } else if !extensions.is_empty() && !repairable {
        Some(format!(
            "当前不能自动安装这些 PHP 扩展：{}",
            extensions.join("、")
        ))
    } else {
        None
    };
    let mut raw = json!({"recommended_php":recommended,"blocked":blocked,"repair_extensions":!extensions.is_empty()&&repairable,"project":p,"components":rows,"missing_extensions":extensions,"php_compatible":compatible,"actions":[],"ssl":if p.ssl&&!p.domain.is_empty(){"申请免费证书并启用自动续期"}else{"未配置公网域名"}});
    if !p.database_init_file.is_empty() {
        let root = Path::new(&p.path).canonicalize()?;
        let file = root.join(&p.database_init_file).canonicalize()?;
        anyhow::ensure!(file.starts_with(&root), "初始化脚本必须在后端项目目录内");
        anyhow::ensure!(
            file.extension().and_then(|v| v.to_str()) == Some("sql")
                && file.metadata()?.len() <= 10 * 1024 * 1024,
            "初始化脚本必须为不超过 10 MB 的 SQL 文件"
        );
        raw["database_init_sha256"] = json!(hex::encode(Sha256::digest(std::fs::read(file)?)));
    }
    raw["selected_php"] = json!(requested_php);
    raw["effective_php"] = json!(p.php);
    let frontend_missing = crate::workspace::dependencies_missing(p);
    raw["requires_install"] = json!(
        rows.iter().any(|r| r["installed"] != true)
            || !extensions.is_empty()
            || p.install_composer
            || frontend_missing
    );
    let hash = hex::encode(Sha256::digest(serde_json::to_vec(&raw)?));
    raw["approval"] = json!(hash);
    Ok(raw)
}
pub fn local_browser_url(s: &State, p: &Project) -> String {
    if !p.frontend_path.is_empty() {
        return format!("http://localhost:{}", p.frontend_port);
    }
    let https = p.ssl
        && s.get::<Certificate>("certificate", &p.id)
            .is_ok_and(|c| c.status == "deployed" && c.domain == p.domain);
    format!(
        "{}://{}:{}",
        if https { "https" } else { "http" },
        if p.domain.is_empty() {
            "localhost"
        } else {
            &p.domain
        },
        p.port
    )
}
pub fn nginx_config(p: &Project, dir: &Path, upstream: u16, cert: Option<(&str, &str)>) -> String {
    // Windows 的 canonicalize 会返回 \\?\ 前缀，Nginx 无法识别这种形式，写入配置前必须去掉。
    let q = |s: &str| {
        s.strip_prefix(r"\\?\UNC\")
            .map(|rest| format!("//{rest}"))
            .unwrap_or_else(|| s.strip_prefix(r"\\?\").unwrap_or(s).to_string())
            .replace('\\', "/")
            .replace('"', "\\\"")
            .replace('$', "\\$")
    };
    let tls=cert.map(|(c,k)|format!("listen {} ssl;\nssl_certificate \"{}\";\nssl_certificate_key \"{}\";\nssl_protocols TLSv1.2 TLSv1.3;",p.port,q(c),q(k))).unwrap_or_else(||format!("listen {}:{};",if p.production{"0.0.0.0"}else{"127.0.0.1"},p.port));
    let rewrite_rules = crate::rewrite::rules(p);
    let extra_http = if cert.is_some() {
        format!("server {{ listen {}:80; server_name {}; location ^~ /.well-known/acme-challenge/ {{ root \"{}\"; }} location / {{ return 301 https://$host:{}$request_uri; }} }}",if p.production{"0.0.0.0"}else{"127.0.0.1"},p.domain,q(&dir.join("challenge").to_string_lossy()),p.port)
    } else {
        String::new()
    };
    format!("worker_processes 1;\npid \"{dir}/nginx.pid\";\nerror_log \"{dir}/nginx-error.log\";\nevents {{ worker_connections 512; }}\nhttp {{\n default_type application/octet-stream;\n types {{ text/html html htm; text/css css; application/javascript js mjs; application/json json; image/gif gif; image/png png; image/jpeg jpg jpeg; image/svg+xml svg; image/x-icon ico; font/woff2 woff2; }}\n access_log \"{dir}/nginx-access.log\";\n client_body_temp_path \"{dir}/client_temp\";\n fastcgi_temp_path \"{dir}/fastcgi_temp\";\n {extra_http}\n server {{ {tls}\nserver_name {domain};\n root \"{root}\";\n index index.php index.html;\n client_max_body_size 128m;\n location ^~ /.well-known/acme-challenge/ {{ root \"{challenge}\"; }}\n location ~ /\\. {{ deny all; }}\n location ~* \\.(env|ini|log|sql|bak|sqlite|db|inc|conf|orig|phar)$ {{ deny all; }}\n location = /composer.json {{ deny all; }}\n location = /composer.lock {{ deny all; }}\n location / {{ {rewrite_rules} }}\n location ~* \\.(?:php[0-9]?|phtml)(?:/|$) {{\n fastcgi_split_path_info ^(.+?\\.php)(/.*)$;\n set $saved_path_info $fastcgi_path_info;\n try_files $fastcgi_script_name =404;\n fastcgi_param PATH_INFO $saved_path_info;\n fastcgi_pass 127.0.0.1:{upstream};\n fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;\n fastcgi_param QUERY_STRING $query_string;\n fastcgi_param REQUEST_METHOD $request_method;\n fastcgi_param CONTENT_TYPE $content_type;\n fastcgi_param CONTENT_LENGTH $content_length;\n fastcgi_param SCRIPT_NAME $fastcgi_script_name;\n fastcgi_param REQUEST_URI $request_uri;\n fastcgi_param DOCUMENT_URI $document_uri;\n fastcgi_param DOCUMENT_ROOT $document_root;\n fastcgi_param SERVER_PROTOCOL $server_protocol;\n fastcgi_param REQUEST_SCHEME $scheme;\n fastcgi_param HTTPS $https if_not_empty;\n fastcgi_param GATEWAY_INTERFACE CGI/1.1;\n fastcgi_param SERVER_SOFTWARE nginx;\n fastcgi_param REMOTE_ADDR $remote_addr;\n fastcgi_param REMOTE_PORT $remote_port;\n fastcgi_param SERVER_ADDR $server_addr;\n fastcgi_param SERVER_PORT $server_port;\n fastcgi_param SERVER_NAME $server_name;\n fastcgi_param REDIRECT_STATUS 200;\n }}\n }}\n}}\n",dir=q(&dir.to_string_lossy()),domain=if p.domain.is_empty(){"localhost"}else{&p.domain},root=q(&p.document_root),challenge=q(&dir.join("challenge").to_string_lossy()))
}
pub fn router_script() -> &'static str {
    r#"<?php
$root = realpath($_SERVER['DOCUMENT_ROOT']);
$url = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH);
$decoded = rawurldecode($url === false ? '/' : $url);
$path = realpath($root . DIRECTORY_SEPARATOR . ltrim($decoded, '/'));
if ($path !== false && strpos($path, $root . DIRECTORY_SEPARATOR) === 0 && is_file($path)) {
    if (preg_match('/(^|\/)\.(?!well-known\/)/', $decoded) || preg_match('/\.(env|ini|log|sql|bak|sqlite|db|inc|conf|orig|phar)$/i', $decoded) || basename($path) === 'composer.json' || basename($path) === 'composer.lock') { http_response_code(403); exit; }
    return false;
}
if (is_file($root . '/index.php')) { $_SERVER['SCRIPT_FILENAME']=$root.'/index.php'; $_SERVER['SCRIPT_NAME']='/index.php'; require $root.'/index.php'; }
elseif (is_file($root . '/index.html')) { readfile($root.'/index.html'); }
else { http_response_code(404); echo 'Not Found'; }
"#
}
pub(crate) async fn child(
    bin: &str,
    args: &[String],
    cwd: &Path,
    log: &Path,
) -> Result<crate::state::OwnedProcess> {
    child_with_env(bin, args, cwd, log, &[]).await
}
pub(crate) async fn child_with_env(
    bin: &str,
    args: &[String],
    cwd: &Path,
    log: &Path,
    env: &[(String, String)],
) -> Result<crate::state::OwnedProcess> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    let mut c = Command::new(bin);
    c.args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd)
        .stdout(Stdio::from(f.try_clone()?))
        .stderr(Stdio::from(f))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        c.process_group(0);
    }
    let mut process = crate::state::OwnedProcess::new(c.spawn()?);
    process.launch = Some(crate::services::Launch {
        bin: bin.into(),
        args: args.to_vec(),
        cwd: cwd.into(),
        log: log.into(),
        env: env.to_vec(),
    });
    Ok(process)
}
pub fn available_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}
pub(crate) async fn wait_port(port: u16) -> Result<()> {
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("端口 {port} 启动超时，请查看运行日志")
}
pub async fn start(s: &State, id: &str, task: &str) -> Result<()> {
    let mut p = s.get::<Project>("project", id)?;
    let selected_php = p.php.clone();
    p.php = effective_php(&p);
    p.detected["effective_php"] = json!(p.php);
    crate::rewrite::validate(&p)?;
    p.detected = detect::scan(Path::new(&p.path))?.detected;
    p.detected["effective_php"] = json!(p.php);
    detect::validate(&p)?;
    anyhow::ensure!(
        !["Hyperf", "Webman"].contains(&p.framework.as_str()),
        "{} 需要专用常驻进程启动方式，当前快速启动不支持，未启动",
        p.framework
    );
    anyhow::ensure!(
        std::net::TcpListener::bind(("127.0.0.1", p.port)).is_ok(),
        "端口 {} 已被占用，请修改端口",
        p.port
    );
    let pl = plan(s, &p).await?;
    anyhow::ensure!(
        pl["blocked"].is_null(),
        "{}",
        pl["blocked"].as_str().unwrap_or("启动环境不兼容")
    );
    anyhow::ensure!(
        s.meta(&format!("install-allowed:{task}")).as_deref() != Some("false")
            || pl["requires_install"] == false,
        "环境已变化，需要重新确认安装方案"
    );
    for row in pl["components"].as_array().unwrap() {
        if row["installed"] == false {
            runtime::install(
                s,
                task,
                row["component"].as_str().unwrap(),
                row["version"].as_str().unwrap(),
            )
            .await?;
        }
    }
    let required = p.detected["extensions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect::<Vec<_>>();
    let php = runtime::ensure_php_extensions(s, task, &p.php, &required).await?;
    let nginx = runtime::find(s, "nginx", &p.nginx)?;
    s.set_meta(&format!("runtime:{}:php", p.id), &php.id)?;
    s.set_meta(&format!("runtime:{}:nginx", p.id), &nginx.id)?;
    let project_root_path = std::path::PathBuf::from(&p.path);
    let project_root = project_root_path.as_path();
    if !project_root.join(".env").exists() {
        if let Some(template) = detect::env_template(project_root) {
            private_file(&project_root.join(".env"), &std::fs::read(&template)?)?;
            let contents = detect::read_small(&project_root.join(".env")).unwrap_or_default();
            if contents
                .lines()
                .any(|line| line.trim_start().starts_with("JWT_SECRET"))
            {
                let secret = format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                );
                env_update(project_root, &[("JWT_SECRET", secret)])?;
                s.log(task, "已生成应用签名密钥");
            }
            s.log(
                task,
                &format!(
                    "已从 {} 创建环境配置",
                    template.file_name().unwrap().to_string_lossy()
                ),
            );
        }
    }
    let rechecked = plan(s, &p).await?;
    anyhow::ensure!(
        rechecked["php_compatible"] != false,
        "所选 PHP 版本不满足项目依赖约束"
    );
    anyhow::ensure!(
        rechecked["missing_extensions"]
            .as_array()
            .is_none_or(|v| v.is_empty()),
        "缺少 PHP 扩展：{}。请添加具备这些扩展的 PHP 运行环境",
        rechecked["missing_extensions"]
    );
    let dir = s.root.join("instances").join(id);
    std::fs::create_dir_all(dir.join("challenge"))?;
    std::fs::create_dir_all(dir.join("logs"))?;
    // Windows 版 Nginx 只创建末级临时目录，父目录不存在时 -t 校验直接失败。
    for temp in [
        "client_temp",
        "fastcgi_temp",
        "temp/proxy_temp",
        "temp/uwsgi_temp",
        "temp/scgi_temp",
    ] {
        std::fs::create_dir_all(dir.join(temp))?;
    }
    let mut children = vec![];
    let result:Result<()>=async {
        if p.needs_mysql&&p.database_mode=="external"{let c=s.get::<crate::database::DbConnection>("connection",id)?;let pool=crate::database::pool(s,&c).await.context("现有数据库连接失败，请修改连接配置")?;pool.close().await;}
        if p.needs_mysql&&p.database_mode!="external" {
            let r=runtime::find(s,"mysql",&p.mysql)?;s.set_meta(&format!("runtime:{}:mysql",p.id),&r.id)?;
            anyhow::ensure!(std::net::TcpListener::bind(("127.0.0.1",p.db_port)).is_ok(),"MySQL 端口占用；请调整端口或配置外部连接");
            let data=dir.join("mysql-data");
            if !data.join("mysql").exists(){std::fs::create_dir_all(&data)?;runtime::run(s,task,Path::new(&r.bin),&["--no-defaults".into(),"--initialize-insecure".into(),format!("--datadir={}",data.display())],Some(&dir),&[]).await?;}
            let db_config=dir.join("mysql.cnf");if !db_config.exists(){private_file(&db_config,b"[mysqld]\n")?;}
            let mut db_args=vec![format!("--defaults-file={}",db_config.display()),format!("--datadir={}",data.display()),"--bind-address=127.0.0.1".into(),format!("--port={}",p.db_port),format!("--socket={}",s.root.join(format!("m-{}.sock",&id[..8])).display()),format!("--pid-file={}",dir.join("mysql.pid").display())];
            if detect::version_tuple(&r.version)>=(8,0,0){db_args.push("--loose-mysqlx=OFF".into());}
            children.push(child(&r.bin,&db_args,&dir,&dir.join("mysql.log")).await?);
            wait_port(p.db_port).await?;
            crate::database::prepare_project(s,&p).await?;
            crate::database::initialize_project(s,&p,task).await?;
        }
        if p.needs_redis {
            anyhow::ensure!(std::net::TcpListener::bind(("127.0.0.1",p.redis_port)).is_ok(),"Redis 端口占用");let r=runtime::find(s,"redis",&p.redis)?;s.set_meta(&format!("runtime:{}:redis",p.id),&r.id)?;let redis_data=dir.join("redis-data");std::fs::create_dir_all(&redis_data)?;
            let redis_config=dir.join("redis.conf");if !redis_config.exists(){private_file(&redis_config,b"# Project Redis configuration\n")?;}
            children.push(child(&r.bin,&redis_args(p.redis_port),&dir,&dir.join("redis.log")).await?);wait_port(p.redis_port).await?;
            env_update(Path::new(&p.path),&[("REDIS_HOST","127.0.0.1".into()),("REDIS_PORT",p.redis_port.to_string()),("REDIS_PASSWORD",crate::credentials::redis_password_file(&redis_config)?)])?;
        }
    if p.install_composer {
        let composer = runtime::find(
            s,
            "composer",
            if detect::version_tuple(&p.php) < (7, 2, 0) {
                "2.2"
            } else {
                "latest"
            },
        )?;
        runtime::run(
            s,
            task,
            Path::new(&php.bin),
            &[
                composer.bin,
                "install".into(),
                "--no-interaction".into(),
                "--prefer-dist".into(),
            ],
            Some(Path::new(&p.path)),
            &[],
        )
        .await?;
    }
    if p.framework == "Laravel" && project_root.join("artisan").is_file() {
        let env = detect::read_small(&project_root.join(".env")).unwrap_or_default();
        let has_key = env
            .lines()
            .find_map(|l| l.trim().strip_prefix("APP_KEY="))
            .is_some_and(|v| !v.trim().trim_matches(['\'', '"']).is_empty());
        if !has_key {
            runtime::run(
                s,
                task,
                Path::new(&php.bin),
                &[
                    "artisan".into(),
                    "key:generate".into(),
                    "--force".into(),
                    "--no-interaction".into(),
                ],
                Some(project_root),
                &[],
            )
            .await?;
        }
    }
        if !p.database_init_file.is_empty()&&p.detected["db_upgrade"]==true&&s.meta(&format!("database-initialized:{}",p.id)).as_deref()==Some("true")&&s.meta(&format!("database-upgraded:{}",p.id)).as_deref()!=Some("true"){
            runtime::run(s,task,Path::new(&php.bin),&["think".into(),"db:upgrade".into()],Some(Path::new(&p.path)),&[]).await?;
            s.set_meta(&format!("database-upgraded:{}",p.id),"true")?;
        }
        let internal=available_port()?;
        if p.php!=selected_php {s.log(task,&format!("检测到旧版验证码与 PHP 8.5 不兼容，本次使用 PHP {}；保留所选版本 {}，不修改业务代码",p.php,selected_php));}
        let php_bin=Path::new(&php.bin);let prefix=php_bin.parent().and_then(Path::parent).context("PHP 路径无效")?;
        let minor=p.php.split('.').take(2).collect::<Vec<_>>().join(".");let fpm=[prefix.join("sbin/php-fpm"),prefix.join(format!("sbin/php-fpm{minor}")),prefix.join(format!("bin/php-fpm{minor}"))].into_iter().find(|path|path.is_file()).unwrap_or_else(||prefix.join("sbin/php-fpm"));let cgi=php_bin.parent().unwrap().join(if cfg!(windows){"php-cgi.exe"}else{"php-cgi"});
        if fpm.is_file(){
            let escape=|p:&Path|p.to_string_lossy().replace('\\',"\\\\").replace('"',"\\\"");
            let conf=format!("[global]\npid = \"{}/php-fpm.pid\"\nerror_log = \"{}/php.log\"\ndaemonize = no\n[project]\nlisten = 127.0.0.1:{internal}\nlisten.allowed_clients = 127.0.0.1\npm = ondemand\npm.max_children = 4\npm.process_idle_timeout = 10s\ncatch_workers_output = yes\nclear_env = no\nchdir = \"{}\"\nphp_admin_value[error_log] = \"{}/php.log\"\n{}\nsecurity.limit_extensions = .php .php5 .phtml\n",escape(&dir),escape(&dir),escape(Path::new(&p.path)),escape(&dir),if p.production{"php_admin_flag[display_errors] = off"}else{""});
            private_file(&dir.join("php-fpm.conf"),conf.as_bytes())?;
            crate::services::apply_project(s,&p,"php",&dir.join("php-fpm.conf"))?;
            children.push(child(&fpm.to_string_lossy(),&["--nodaemonize".into(),"--fpm-config".into(),dir.join("php-fpm.conf").to_string_lossy().into()],Path::new(&p.path),&dir.join("php.log")).await?);
        }else{anyhow::ensure!(cgi.is_file(),"所选 PHP 环境缺少 PHP-FPM / php-cgi，请选择完整发行环境");children.push(child(&cgi.to_string_lossy(),&["-b".into(),format!("127.0.0.1:{internal}")],Path::new(&p.path),&dir.join("php.log")).await?);}
        wait_port(internal).await?;
        s.set_meta(&format!("upstream:{id}"),&internal.to_string())?;
        let certificate=s.get::<Certificate>("certificate",id).ok().filter(|c|p.ssl&&c.domain==p.domain);
        let config=nginx_config(&p,&dir,internal,certificate.as_ref().map(|c|(c.cert_file.as_str(),c.key_file.as_str())));private_file(&dir.join("nginx.conf"),config.as_bytes())?;
        crate::services::apply_project(s,&p,"nginx",&dir.join("nginx.conf"))?;
        let prefix=format!("{}/",dir.display());runtime::run(s,task,Path::new(&nginx.bin),&["-t".into(),"-p".into(),prefix.clone(),"-c".into(),dir.join("nginx.conf").to_string_lossy().into()],Some(&dir),&[]).await?;
        children.push(child(&nginx.bin,&["-p".into(),prefix,"-c".into(),dir.join("nginx.conf").to_string_lossy().into(),"-g".into(),"daemon off;".into()],&dir,&dir.join("nginx.log")).await?);
        wait_port(p.port).await?;
        let resp=if let Some(c)=certificate.as_ref(){let client=reqwest::Client::builder().resolve(&c.domain,std::net::SocketAddr::from(([127,0,0,1],p.port))).build()?;client.get(format!("https://{}:{}/",c.domain,p.port)).timeout(std::time::Duration::from_secs(20)).send().await?}else{s.http.get(format!("http://127.0.0.1:{}/",p.port)).timeout(std::time::Duration::from_secs(20)).send().await?};
        if resp.status().is_server_error(){s.log(task,&format!("服务已运行，但项目返回 HTTP {}，请查看 PHP 日志",resp.status()));p.status="app_error".into();}else{p.status="running".into();s.log(task,&format!("站点检查完成 · HTTP {}",resp.status()));}
        if let Some(frontend)=crate::workspace::start_frontend(s,&p,task,&dir).await?{children.push(frontend);}
        Ok(())
    }.await;
    if let Err(e) = result {
        for c in children.iter_mut().rev() {
            #[cfg(windows)]
            if let Some(pid) = c.id() {
                let _ = tokio::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .output()
                    .await;
            }
            let _ = c.kill().await;
        }
        p.status = "error".into();
        p.php = selected_php.clone();
        s.put("project", id, &p)?;
        return Err(e);
    }
    if p.install_composer && Path::new(&p.path).join("vendor/autoload.php").exists() {
        p.install_composer = false;
    }
    crate::services::capture(s, &p, &children)?;
    p.php = selected_php;
    s.children.lock().await.insert(id.into(), children);
    s.put("project", id, &p)?;
    s.set_meta(&format!("desired:{id}"), "running")?;
    if p.ssl && !p.domain.is_empty() && s.get::<Certificate>("certificate", id).is_err() {
        s.log(task, "开始自动申请免费 SSL（HTTP-01 要求公网端口 80 可达）");
        if let Err(e) = crate::ssl::issue(s, &p, task, false).await {
            s.log(task, &format!("项目已启动，HTTPS 待完成：{e:#}"));
        }
    }
    Ok(())
}
pub async fn stop(s: &State, id: &str) -> Result<()> {
    if let Some(mut children) = s.children.lock().await.remove(id) {
        for c in children.iter_mut().rev() {
            #[cfg(windows)]
            if let Some(pid) = c.id() {
                let _ = tokio::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .output()
                    .await;
            }
            #[cfg(unix)]
            if let Some(pid) = c.id() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
            if tokio::time::timeout(std::time::Duration::from_secs(5), c.wait())
                .await
                .is_err()
            {
                let _ = c.kill().await;
            }
        }
    }
    let mut p = s.get::<Project>("project", id)?;
    p.status = "stopped".into();
    s.put("project", id, &p)?;
    s.set_meta(&format!("desired:{id}"), "stopped")?;
    Ok(())
}
pub async fn stop_all(s: &State) {
    let ids = s.children.lock().await.keys().cloned().collect::<Vec<_>>();
    for id in ids {
        if id.starts_with("service:") {
            let _ = crate::services::stop_owned(s, &id).await;
            continue;
        }
        let desired = s.meta(&format!("desired:{id}"));
        let _ = stop(s, &id).await;
        if s.server {
            if let Some(v) = desired {
                let _ = s.set_meta(&format!("desired:{id}"), &v);
            }
        }
    }
}
pub fn restore(s: State) {
    tokio::spawn(async move {
        for p in s.list::<Project>("project").unwrap_or_default() {
            if s.meta(&format!("desired:{}", p.id)).as_deref() != Some("running") {
                continue;
            }
            let Ok(t) = s.task(&format!("恢复 {}", p.name), "restore") else {
                continue;
            };
            let key = format!("project:{}", p.id);
            if !s.operations.lock().await.insert(key.clone()) {
                continue;
            }
            let result: Result<()> = async {
                let pl = plan(&s, &p).await?;
                anyhow::ensure!(
                    pl["components"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|r| r["installed"] == true)
                        && !p.install_composer
                        && pl["repair_extensions"] != true
                        && pl["blocked"].is_null(),
                    "环境已变化，需要重新确认后启动"
                );
                start(&s, &p.id, &t.id).await
            }
            .await;
            s.finish(&t.id, &result);
            s.operations.lock().await.remove(&key);
        }
    });
}
pub async fn sync_status(s: &State) -> Result<()> {
    let mut map = s.children.lock().await;
    let mut exited = vec![];
    for (id, children) in map.iter_mut() {
        if children
            .iter_mut()
            .any(|c| c.try_wait().ok().flatten().is_some())
        {
            exited.push(id.clone());
        }
    }
    for id in exited {
        map.remove(&id);
        if let Ok(mut p) = s.get::<Project>("project", &id) {
            p.status = "error".into();
            s.put("project", &id, &p)?;
        }
    }
    Ok(())
}
pub fn logs(s: &State, id: &str, kind: &str) -> Result<String> {
    anyhow::ensure!(
        [
            "php",
            "nginx",
            "nginx-error",
            "nginx-access",
            "mysql",
            "redis",
            "frontend"
        ]
        .contains(&kind),
        "未知日志类型"
    );
    let _ = s.get::<Project>("project", id)?;
    let path = s
        .root
        .join("instances")
        .join(id)
        .join(format!("{kind}.log"));
    tail(&path)
}
pub fn tail(path: &Path) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    if !path.exists() {
        return Ok(String::new());
    }
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(100_000)))?;
    let mut data = vec![];
    f.read_to_end(&mut data)?;
    Ok(String::from_utf8_lossy(&data).into())
}
pub fn env_update(root: &Path, values: &[(&str, String)]) -> Result<()> {
    let path = root.join(".env");
    let original = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        std::fs::read_to_string(root.join(".env.example")).unwrap_or_default()
    };
    let mut lines = original.lines().map(String::from).collect::<Vec<_>>();
    for (key, value) in values {
        anyhow::ensure!(!value.contains(['\n', '\r', '\0']), "环境变量值不允许换行");
        let escaped = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('$', "\\$");
        let line = format!("{key}=\"{escaped}\"");
        if let Some(i) = lines
            .iter()
            .position(|l| l.trim_start().starts_with(&format!("{key}=")))
        {
            lines[i] = line
        } else {
            lines.push(line)
        }
    }
    if path.exists() {
        let backup = root.join(format!(
            ".env.pqs-backup-{}",
            chrono::Utc::now().format("%Y%m%d%H%M%S")
        ));
        private_file(&backup, original.as_bytes())?;
    }
    private_file(&path, format!("{}\n", lines.join("\n")).as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_destination_prefers_frontend() {
        let temp = tempfile::tempdir().unwrap();
        let state = crate::state::Inner::open(temp.path().into(), false).unwrap();
        let mut project = Project {
            port: 8081,
            ..Default::default()
        };
        assert_eq!(local_browser_url(&state, &project), "http://localhost:8081");
        project.frontend_path = "/workspace/admin".into();
        project.frontend_port = 5174;
        assert_eq!(local_browser_url(&state, &project), "http://localhost:5174");
    }
    #[test]
    fn env_preserves_unrelated() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join(".env"), "APP_KEY=existing\nDB_DATABASE=old\n").unwrap();
        env_update(t.path(), &[("DB_DATABASE", "new".into())]).unwrap();
        let v = std::fs::read_to_string(t.path().join(".env")).unwrap();
        assert!(v.contains("APP_KEY=existing"));
        assert!(v.contains("DB_DATABASE=\"new\""));
    }
    #[test]
    fn router_blocks_secrets() {
        assert!(router_script().contains("composer.lock"));
        assert!(router_script().contains("http_response_code(403)"));
    }
    #[test]
    fn nginx_config_drops_windows_verbatim_prefix() {
        let p = Project {
            port: 8099,
            document_root: r"\\?\C:\proj\public".into(),
            path: r"\\?\C:\proj".into(),
            ..Default::default()
        };
        let conf = nginx_config(&p, Path::new(r"C:\data\instances\x"), 9000, None);
        assert!(!conf.contains("//?/"), "Nginx 无法识别 Windows 扩展长度前缀");
        assert!(conf.contains(r#"root "C:/proj/public""#), "网站根目录必须写成可识别的形式");
    }

    #[test]
    fn redis_arguments_stay_relative() {
        let args = redis_args(6380);
        for arg in &args {
            assert!(
                !arg.contains(':') && !arg.contains('\\'),
                "Redis 兼容构建不接受带盘符或反斜杠的参数：{arg}"
            );
        }
        assert_eq!(args.first().map(String::as_str), Some("redis.conf"));
        assert_eq!(args.last().map(String::as_str), Some("yes"));
        assert!(args.windows(2).any(|w| w == ["--port", "6380"]));
        assert!(args.windows(2).any(|w| w == ["--dir", "redis-data"]));
    }

    #[test]
    fn plan_labels_windows_redis_honestly() {
        assert_eq!(
            install_action("redis", true),
            "下载安装（Windows 兼容构建）",
            "Windows 上没有 Redis 官方发行包，计划必须写明实际安装的是兼容构建"
        );
        assert_eq!(install_action("redis", false), "下载安装");
        assert_eq!(install_action("mysql", true), "下载安装");
        assert_eq!(install_action("php", false), "下载安装");
    }
}
