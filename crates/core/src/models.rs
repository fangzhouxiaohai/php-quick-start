use serde::{Deserialize, Serialize};

fn php_default() -> String {
    "8.4".into()
}
fn mysql_default() -> String {
    "8.4".into()
}
fn redis_default() -> String {
    "7.4".into()
}
fn nginx_default() -> String {
    "stable".into()
}
fn host_default() -> String {
    "127.0.0.1".into()
}
fn tz_default() -> String {
    "Asia/Shanghai".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub id: String,
    pub layout_version: u32,
    pub name: String,
    pub path: String,
    pub framework: String,
    pub document_root: String,
    pub rewrite_rules: Option<String>,
    pub deprecation_compatibility: bool,
    pub php: String,
    pub nginx: String,
    pub workspace_root: String,
    pub frontend_path: String,
    pub frontend_script: String,
    pub frontend_proxy: String,
    pub frontend_port: u16,
    pub node: String,
    pub mysql: String,
    pub redis: String,
    pub port: u16,
    pub database: String,
    pub db_user: String,
    pub db_host: String,
    pub db_port: u16,
    pub redis_port: u16,
    pub needs_mysql: bool,
    pub database_mode: String,
    pub database_init_file: String,
    pub needs_redis: bool,
    pub install_composer: bool,
    pub domain: String,
    pub ssl: bool,
    pub ca: String,
    pub email: String,
    pub production: bool,
    pub status: String,
    pub manual: bool,
    pub detected: serde_json::Value,
}
impl Default for Project {
    fn default() -> Self {
        Self {
            id: String::new(),
            layout_version: 2,
            name: String::new(),
            path: String::new(),
            framework: "原生 PHP".into(),
            document_root: String::new(),
            rewrite_rules: None,
            deprecation_compatibility: true,
            php: php_default(),
            nginx: nginx_default(),
            workspace_root: String::new(),
            frontend_path: String::new(),
            frontend_script: "dev".into(),
            frontend_proxy: "/api".into(),
            frontend_port: 5173,
            node: "24".into(),
            mysql: mysql_default(),
            redis: redis_default(),
            port: 8080,
            database: String::new(),
            db_user: String::new(),
            db_host: host_default(),
            db_port: 3307,
            redis_port: 6380,
            needs_mysql: false,
            database_mode: "managed".into(),
            database_init_file: String::new(),
            needs_redis: false,
            install_composer: false,
            domain: String::new(),
            ssl: true,
            ca: "letsencrypt".into(),
            email: String::new(),
            production: false,
            status: "stopped".into(),
            manual: false,
            detected: serde_json::Value::Null,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Runtime {
    pub id: String,
    pub component: String,
    pub version: String,
    pub bin: String,
    pub source: String,
    pub managed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub created_at: String,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub log: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub project_id: String,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    pub command: String,
    pub args: Vec<String>,
    pub timeout: u64,
    pub system: bool,
    pub next_run: Option<String>,
    pub last_run: Option<String>,
    pub last_result: String,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "php".into(),
            project_id: String::new(),
            cron: "0 2 * * *".into(),
            timezone: tz_default(),
            enabled: true,
            command: String::new(),
            args: vec![],
            timeout: 300,
            system: false,
            next_run: None,
            last_run: None,
            last_result: String::new(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Certificate {
    pub id: String,
    pub project_id: String,
    pub domain: String,
    pub ca: String,
    pub status: String,
    pub expires_at: Option<String>,
    pub last_error: Option<String>,
    pub cert_file: String,
    pub key_file: String,
}
