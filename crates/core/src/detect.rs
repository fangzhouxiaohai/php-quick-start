use crate::{models::Project, state::State};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;

const RULES: &[(&str, &str, &[&str])] = &[
    ("Laravel", "laravel/framework", &["public"]),
    ("Laravel", "laravel/lumen-framework", &["public"]),
    ("Symfony", "symfony/framework-bundle", &["public", "web"]),
    ("ThinkPHP", "topthink/framework", &["public"]),
    (
        "Yii2",
        "yiisoft/yii2",
        &["web", "frontend/web", "backend/web"],
    ),
    ("Yii", "yiisoft/yii", &[""]),
    ("CodeIgniter", "codeigniter4/framework", &["public"]),
    ("CakePHP", "cakephp/cakephp", &["webroot"]),
    ("Laminas", "laminas/laminas-mvc", &["public"]),
    ("Mezzio", "mezzio/mezzio", &["public"]),
    ("Slim", "slim/slim", &["public"]),
    ("Hyperf", "hyperf/framework", &["public"]),
    ("Webman", "workerman/webman-framework", &["public"]),
];
pub fn read_small(path: &Path) -> Option<String> {
    let m = path.metadata().ok()?;
    if m.len() > 2_000_000 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub fn version_tuple(v: &str) -> (u32, u32, u32) {
    let mut n = v.trim_start_matches('v').split('.').map(|s| {
        s.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u32>()
            .unwrap_or(0)
    });
    (
        n.next().unwrap_or(0),
        n.next().unwrap_or(0),
        n.next().unwrap_or(0),
    )
}
pub fn satisfies(version: &str, constraint: &str) -> bool {
    if constraint.trim().is_empty() || constraint.trim() == "*" {
        return true;
    }
    constraint
        .split('|')
        .filter(|s| !s.trim().is_empty())
        .any(|branch| {
            let branch = branch.replace(',', " ");
            branch.split_whitespace().all(|part| {
                let v = version_tuple(version);
                if let Some(rest) = part.strip_prefix('^') {
                    let min = version_tuple(rest);
                    let upper = if min.0 > 0 {
                        (min.0 + 1, 0, 0)
                    } else {
                        (0, min.1 + 1, 0)
                    };
                    return v >= min && v < upper;
                }
                if let Some(rest) = part.strip_prefix('~') {
                    let min = version_tuple(rest);
                    let upper = if rest.split('.').count() >= 3 {
                        (min.0, min.1 + 1, 0)
                    } else {
                        (min.0 + 1, 0, 0)
                    };
                    return v >= min && v < upper;
                }
                for op in [">=", "<=", "!=", ">", "<", "==", "="] {
                    if let Some(rest) = part.strip_prefix(op) {
                        let w = version_tuple(rest);
                        return match op {
                            ">=" => v >= w,
                            "<=" => v <= w,
                            ">" => v > w,
                            "<" => v < w,
                            "!=" => v != w,
                            _ => v == w,
                        };
                    }
                }
                if part.contains('*') || part.contains('x') {
                    let prefix = part.trim_end_matches(['*', 'x', '.']);
                    return version == prefix || version.starts_with(&format!("{prefix}."));
                }
                let n = part.split('.').count();
                let w = version_tuple(part);
                if n <= 2 {
                    v.0 == w.0 && (n == 1 || v.1 == w.1)
                } else {
                    v == w
                }
            })
        })
}

pub fn env_template(root: &Path) -> Option<std::path::PathBuf> {
    [".env.example", ".example.env", ".env.dist"]
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file())
}
pub fn scan(path: &Path) -> Result<Project> {
    let root = crate::workspace::backend_root(path).context("项目目录不存在")?;
    anyhow::ensure!(root.is_dir(), "请选择项目文件夹");
    let manifest: Value = read_small(&root.join("composer.json"))
        .map(|v| serde_json::from_str(&v))
        .transpose()
        .context("composer.json 格式错误")?
        .unwrap_or(json!({}));
    let mut packages = manifest
        .get("require")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let lock: Value = read_small(&root.join("composer.lock"))
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or(json!({}));
    if let Some(list) = Some(
        ["packages", "packages-dev"]
            .iter()
            .flat_map(|key| lock[*key].as_array().into_iter().flatten())
            .cloned()
            .collect::<Vec<Value>>(),
    ) {
        for p in list {
            if let Some(n) = p["name"].as_str() {
                packages.entry(n).or_insert(p["version"].clone());
            }
        }
    }
    let mut evidence = vec![];
    let mut framework = "原生 PHP";
    let mut candidates = vec!["public", "web", "webroot", ""];
    for (name, package, roots) in RULES {
        if packages.contains_key(*package) {
            framework = name;
            candidates = roots.to_vec();
            evidence.push(format!("Composer: {package}"));
            break;
        }
    }
    if framework == "原生 PHP" {
        if root.join("wp-includes/version.php").exists() {
            framework = "WordPress";
            candidates = vec![""];
            evidence.push("wp-includes/version.php".into())
        } else if root.join("core/lib/Drupal.php").exists() || packages.contains_key("drupal/core")
        {
            framework = "Drupal";
            candidates = vec!["web", ""];
            evidence.push("Drupal 核心".into())
        } else if root
            .join("administrator/manifests/files/joomla.xml")
            .exists()
        {
            framework = "Joomla";
            candidates = vec![""];
            evidence.push("Joomla manifest".into())
        } else if root.join("artisan").exists() {
            framework = "Laravel";
            candidates = vec!["public"];
            evidence.push("artisan".into())
        } else if root.join("think").exists() {
            framework = "ThinkPHP";
            candidates = vec!["public", ""];
            evidence.push("think".into())
        } else if root.join("protected/yiic").exists() {
            framework = "Yii";
            candidates = vec![""];
            evidence.push("protected/yiic".into())
        }
    }
    let document = candidates
        .iter()
        .find(|p| {
            root.join(p).join("index.php").exists() || root.join(p).join("index.html").exists()
        })
        .copied()
        .unwrap_or("");
    let mut constraints = vec![];
    for key in ["require", "require-dev"] {
        if let Some(c) = manifest[key]["php"].as_str() {
            constraints.push(c.to_string());
        }
    }
    if let Some(list) = Some(
        ["packages", "packages-dev"]
            .iter()
            .flat_map(|key| lock[*key].as_array().into_iter().flatten())
            .cloned()
            .collect::<Vec<Value>>(),
    ) {
        for p in list {
            if let Some(c) = p["require"]["php"].as_str() {
                constraints.push(c.to_string());
            }
        }
    }
    let versions = [
        "8.4.99", "8.5.99", "8.6.99", "8.3.99", "8.2.99", "8.1.99", "8.0.99", "7.4.99", "7.3.99",
        "7.2.99", "7.1.99", "7.0.99", "5.6.99",
    ];
    let chosen = versions
        .iter()
        .find(|v| constraints.iter().all(|c| satisfies(v, c)))
        .copied();
    let php = chosen
        .map(|v| v.rsplit_once('.').unwrap().0)
        .unwrap_or("8.4");
    let env = read_small(&root.join(".env"))
        .or_else(|| env_template(&root).and_then(|p| read_small(&p)))
        .unwrap_or_default();
    let envmap: std::collections::HashMap<&str, &str> = env
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            Some((k.trim(), v.trim().trim_matches(['\'', '"'])))
        })
        .collect();
    let needs_mysql = envmap
        .get("DB_CONNECTION")
        .is_some_and(|v| ["mysql", "mariadb"].contains(v))
        || envmap.contains_key("DB_DATABASE")
        || envmap.get("DB_TYPE").is_some_and(|v| *v == "mysql")
        || envmap.contains_key("DB_NAME")
        || framework == "WordPress"
        || manifest["require"]["ext-mysqli"].is_string()
        || manifest["require"]["ext-pdo_mysql"].is_string();
    let needs_redis = packages.contains_key("predis/predis")
        || packages.contains_key("ext-redis")
        || envmap.get("CACHE_STORE").is_some_and(|v| *v == "redis")
        || envmap
            .get("QUEUE_CONNECTION")
            .is_some_and(|v| *v == "redis");
    let mut extensions = manifest["require"]
        .as_object()
        .map(|m| {
            m.keys()
                .filter_map(|k| k.strip_prefix("ext-").map(String::from))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if let Some(list) = Some(
        ["packages", "packages-dev"]
            .iter()
            .flat_map(|key| lock[*key].as_array().into_iter().flatten())
            .cloned()
            .collect::<Vec<Value>>(),
    ) {
        for p in list {
            if let Some(r) = p["require"].as_object() {
                extensions.extend(
                    r.keys()
                        .filter_map(|k| k.strip_prefix("ext-").map(String::from)),
                );
            }
        }
    }
    if let Some(dev) = manifest["require-dev"].as_object() {
        extensions.extend(
            dev.keys()
                .filter_map(|k| k.strip_prefix("ext-").map(String::from)),
        );
    }
    constraints.sort();
    constraints.dedup();
    extensions.sort();
    extensions.dedup();
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let safe_name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let database = envmap
        .get("DB_DATABASE")
        .or_else(|| envmap.get("DB_NAME"))
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string())
        .unwrap_or_else(|| {
            if safe_name.trim_matches('_').is_empty() {
                "project_db".into()
            } else {
                safe_name.clone()
            }
        });
    let warning = if ["Hyperf", "Webman"].contains(&framework) {
        Some(
            "此项目需要常驻进程模式，请使用计划任务或终端启动其专用服务；普通 FastCGI 模式不能代替",
        )
    } else if chosen.is_none() {
        Some("未找到满足所有 PHP 约束的默认版本，请手动选择并验证")
    } else {
        None
    };
    let mut initial_sql = Vec::new();
    for folder in [root.clone(), root.join("sql"), root.join("database")] {
        if let Ok(entries) = std::fs::read_dir(&folder) {
            for item in entries.filter_map(|e| e.ok()) {
                let path = item.path();
                let name = item.file_name().to_string_lossy().to_ascii_lowercase();
                if item.file_type().is_ok_and(|t| t.is_file())
                    && name.ends_with(".sql")
                    && !name.contains("patch")
                    && !name.contains("postgres")
                    && !name.contains("pgsql")
                    && (name.starts_with("ry_")
                        || ["schema.sql", "database.sql", "install.sql", "mysql.sql"]
                            .contains(&name.as_str()))
                {
                    initial_sql.push(
                        path.strip_prefix(&root)?
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
    }
    initial_sql.sort();
    let mut project = Project {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        path: root.to_string_lossy().into(),
        framework: framework.into(),
        document_root: root.join(document).to_string_lossy().into(),
        php: php.into(),
        database,
        database_init_file: if needs_mysql {
            initial_sql.first().cloned().unwrap_or_default()
        } else {
            String::new()
        },
        needs_mysql,
        needs_redis,
        install_composer: root.join("composer.json").exists()
            && !root.join("vendor/autoload.php").exists(),
        detected: json!({"initial_sql":initial_sql,"db_upgrade":read_small(&root.join("app/command/DbUpgradeCommand.php")).is_some_and(|text|text.contains("db:upgrade")),"evidence":evidence,"php_constraints":constraints,"extensions":extensions,"warning":warning,"env_exists":root.join(".env").exists(),"entry_exists":root.join(document).join("index.php").exists()}),
        ..Default::default()
    };
    crate::workspace::attach(&mut project, path)?;
    Ok(project)
}
pub fn validate(p: &Project) -> Result<()> {
    let root = Path::new(&p.path).canonicalize()?;
    let doc = Path::new(&p.document_root).canonicalize()?;
    anyhow::ensure!(doc.starts_with(&root), "网站根目录必须在项目目录内");
    anyhow::ensure!(
        p.port > 0 && p.db_port > 0 && p.redis_port > 0,
        "端口不能为零"
    );
    for value in [&p.path, &p.document_root, &p.name] {
        anyhow::ensure!(
            !value.contains(['\n', '\r', '\0']),
            "配置中不允许换行或空字符"
        );
    }
    if !p.domain.is_empty() {
        anyhow::ensure!(
            p.domain.len() <= 253
                && p.domain.split('.').all(|l| !l.is_empty()
                    && l.len() <= 63
                    && !l.starts_with('-')
                    && !l.ends_with('-')
                    && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            "请输入合法域名，不含协议、端口或通配符"
        );
    }
    for v in [&p.database, &p.db_user] {
        anyhow::ensure!(
            v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || (std::ptr::eq(v,&p.database) && c == '-')),
            "数据库名称支持英文字母、数字、下划线和横线；账号支持英文字母、数字与下划线（最长 64 位）"
        );
    }
    for v in [&p.php, &p.mysql, &p.redis, &p.nginx, &p.node] {
        anyhow::ensure!(
            v.len() < 32
                && v.chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c.is_ascii_lowercase()),
            "版本格式无效"
        );
    }
    Ok(())
}
pub fn import(state: &State, path: &str) -> Result<Project> {
    let mut p = scan(Path::new(path))?;
    if state
        .list::<Project>("project")?
        .iter()
        .any(|x| x.path == p.path)
    {
        anyhow::bail!("项目已导入")
    };
    let used = state.list::<Project>("project")?;
    let free = |start: u16| -> Result<u16> {
        (start..65000)
            .find(|port| {
                !used
                    .iter()
                    .any(|x| [x.port, x.db_port, x.redis_port, x.frontend_port].contains(port))
                    && std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()
            })
            .context("没有可用端口")
    };
    p.port = free(8080)?;
    p.db_port = free(3307)?;
    p.redis_port = free(6380)?;
    p.frontend_port = free(5173)?;
    if let Some(env) = read_small(&Path::new(&p.path).join(".env")) {
        let vars = env
            .lines()
            .filter_map(|l| {
                if l.trim_start().starts_with('#') {
                    None
                } else {
                    l.split_once('=')
                        .map(|(k, v)| (k.trim(), v.trim().trim_matches(['\'', '"'])))
                }
            })
            .collect::<std::collections::HashMap<_, _>>();
        if p.needs_mysql && vars.get("DB_HOST").is_some_and(|v| !v.is_empty()) {
            p.database_mode = "external".into();
            p.db_host = vars["DB_HOST"].into();
            p.db_user = vars
                .get("DB_USERNAME")
                .or_else(|| vars.get("DB_USER"))
                .unwrap_or(&"root")
                .to_string();
            p.db_port = vars
                .get("DB_PORT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(3306);
            let c = crate::database::DbConnection {
                id: p.id.clone(),
                name: format!("{} · 现有数据库", p.name),
                host: p.db_host.clone(),
                port: p.db_port,
                username: p.db_user.clone(),
                database: p.database.clone(),
                tls: false,
            };
            state.store_secret(
                &format!("db:{}", p.id),
                vars.get("DB_PASSWORD")
                    .or_else(|| vars.get("DB_PASS"))
                    .unwrap_or(&""),
            )?;
            state.put("connection", &c.id, &c)?;
        }
    }
    state.put("project", &p.id, &p)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composer_single_pipe_constraints() {
        assert!(satisfies("8.4.28", "^7.4|^8.0"));
        assert!(!satisfies("8.2.36", ">=8.4.1"));
    }
    #[test]
    fn constraints() {
        assert!(satisfies("8.4.2", "^8.1"));
        assert!(!satisfies("8.4.2", "~8.3.0"));
        assert!(satisfies("7.4.33", ">=7.2 <8.0"));
        assert!(satisfies("5.6.40", "^5.6 || ^7.0"));
        assert!(!satisfies("8.0.2", "7.*"));
    }
    #[test]
    fn laravel_entry_and_lock() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("public")).unwrap();
        std::fs::write(d.path().join("public/index.php"), "<?php").unwrap();
        std::fs::write(
            d.path().join("composer.json"),
            r#"{"require":{"laravel/framework":"^10","php":"^8.1"}}"#,
        )
        .unwrap();
        let p = scan(d.path()).unwrap();
        assert_eq!(p.framework, "Laravel");
        assert!(p.document_root.ends_with("public"));
        assert_eq!(p.php, "8.4");
        assert!(p.install_composer);
    }
    #[test]
    fn outside_document_root_rejected() {
        let d = tempfile::tempdir().unwrap();
        let mut p = scan(d.path()).unwrap();
        p.document_root = "/".into();
        assert!(validate(&p).is_err());
    }
    #[test]
    fn detect_database_and_redis() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(".env.example"),
            "DB_CONNECTION=mysql\nDB_DATABASE=orders\nCACHE_STORE=redis\n",
        )
        .unwrap();
        let p = scan(d.path()).unwrap();
        assert!(p.needs_mysql && p.needs_redis);
        assert_eq!(p.database, "orders");
    }
}
