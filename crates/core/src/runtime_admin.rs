use crate::{
    models::{Project, Runtime},
    runtime,
    state::{private_file, State},
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::process::Command;

pub fn config_schema() -> Value {
    let mut fields = json!([
      {"group":"运行限制","key":"memory_limit","label":"单次请求内存上限","description":"每个请求最多可使用的内存；256M 表示 256 兆字节，-1 表示不限。","type":"size","default":"256M","unlimited":true},
      {"group":"运行限制","key":"max_execution_time","label":"脚本执行时限（秒）","description":"网页脚本最长执行时间；0 表示不限制。","type":"number","min":0,"max":86400,"default":"30"},
      {"group":"运行限制","key":"max_input_time","label":"请求解析时限（秒）","description":"解析上传和表单数据的时间；-1 表示使用脚本执行时限。","type":"number","min":-1,"max":86400,"default":"60"},
      {"group":"运行限制","key":"max_input_vars","label":"表单变量数量上限","description":"单次请求最多接收的表单变量数量。","type":"number","min":1,"max":1000000,"default":"1000"},
      {"group":"文件上传","key":"file_uploads","label":"允许文件上传","description":"是否允许通过网页上传文件。","type":"boolean","default":"1"},
      {"group":"文件上传","key":"upload_max_filesize","label":"单个上传文件大小上限","description":"一个上传文件允许的最大大小；64M 表示 64 兆字节。","type":"size","default":"64M"},
      {"group":"文件上传","key":"post_max_size","label":"请求数据总大小上限","description":"整个表单和上传内容的总大小，应不小于单个上传文件上限。","type":"size","default":"64M"},
      {"group":"文件上传","key":"max_file_uploads","label":"单次上传文件数量上限","description":"单次请求可同时上传的文件数量。","type":"number","min":1,"max":1000,"default":"20"},
      {"group":"错误与日志","key":"display_errors","label":"在网页显示错误","description":"开发调试时可开启；项目生产模式会强制关闭此项。","type":"boolean","default":"0"},
      {"group":"错误与日志","key":"log_errors","label":"记录错误日志","description":"将 PHP 错误写入日志，项目日志可在工作台查看。","type":"boolean","default":"1"},
      {"group":"错误与日志","key":"error_reporting","label":"错误记录范围","description":"选择需要报告的错误级别。","type":"select","default":"E_ALL","options":[{"value":"E_ALL","label":"全部错误与提示"},{"value":"E_ALL & ~E_DEPRECATED & ~E_STRICT","label":"忽略弃用与严格提示"},{"value":"0","label":"关闭错误报告"}]},
      {"group":"安全","key":"expose_php","label":"显示 PHP 版本标识","description":"是否在响应头公开 PHP 标识；建议关闭。","type":"boolean","default":"0"},
      {"group":"安全","key":"allow_url_fopen","label":"允许读取远程网址","description":"允许文件读取函数访问网络网址；不影响独立的网络请求扩展。","type":"boolean","default":"1"},
      {"group":"时区与会话","key":"date.timezone","label":"默认时区","description":"PHP 日期和时间函数使用的默认时区。","type":"select","default":"Asia/Shanghai","options":[{"value":"Asia/Shanghai","label":"中国标准时间"},{"value":"UTC","label":"协调世界时"},{"value":"Asia/Tokyo","label":"日本标准时间"},{"value":"America/New_York","label":"美国纽约时间"},{"value":"Europe/London","label":"英国伦敦时间"}]},
      {"group":"时区与会话","key":"session.cookie_httponly","label":"禁止脚本读取会话凭据","description":"限制网页脚本读取会话 Cookie，建议开启。","type":"boolean","default":"1"},
      {"group":"时区与会话","key":"session.cookie_samesite","label":"跨站会话策略","description":"控制跨站请求是否携带会话 Cookie。","type":"select","default":"Lax","options":[{"value":"Lax","label":"适度限制"},{"value":"Strict","label":"严格限制"},{"value":"None","label":"允许跨站（需要安全连接）"}]},
      {"group":"性能","key":"opcache.enable","label":"启用脚本编译缓存","description":"缓存编译后的 PHP 脚本，提高重复请求性能。","type":"boolean","default":"1"},
      {"group":"性能","key":"opcache.memory_consumption","label":"编译缓存内存（兆字节）","description":"供脚本编译缓存使用的内存容量。","type":"number","min":8,"max":4096,"default":"128"}
    ]);
    fields.as_array_mut().unwrap().extend(
        crate::settings_schema::schema("php")
            .as_array()
            .unwrap()
            .clone(),
    );
    fields
}
fn digest(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}
fn parse_ini(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with([';', '#', '[']) {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            let value = value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['\'', '"']);
            Some((key.trim().to_ascii_lowercase(), value.to_string()))
        })
        .collect()
}
fn php_runtime(s: &State, id: &str) -> Result<Runtime> {
    let r = s.get::<Runtime>("runtime", id)?;
    anyhow::ensure!(r.component == "php", "仅 PHP 支持此操作");
    Ok(r)
}
async fn config_path(r: &Runtime) -> Result<PathBuf> {
    let output = Command::new(&r.bin)
        .args(["-r", "echo json_encode(['file'=>php_ini_loaded_file()]);"])
        .kill_on_drop(true)
        .output()
        .await?;
    let info: Value = serde_json::from_slice(&output.stdout).context("无法读取 PHP 配置位置")?;
    if let Some(file) = info["file"].as_str() {
        return Ok(file.into());
    }
    anyhow::ensure!(r.managed, "此外部 PHP 未加载主配置文件，请先为它设置主配置");
    let bin = Path::new(&r.bin).parent().context("PHP 路径无效")?;
    Ok(if cfg!(windows) {
        bin.join("php.ini")
    } else {
        bin.parent().context("PHP 路径无效")?.join("lib/php.ini")
    })
}
pub async fn config(s: &State, id: &str) -> Result<Value> {
    let r = php_runtime(s, id)?;
    let path = config_path(&r).await?;
    let text = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let parsed = parse_ini(&text);
    let output = Command::new(&r.bin)
        .args(["-r", "echo json_encode(ini_get_all(null,false));"])
        .kill_on_drop(true)
        .output()
        .await?;
    let actual: Value = serde_json::from_slice(&output.stdout).context("无法读取 PHP 当前配置")?;
    let mut schema = config_schema();
    schema
        .as_array_mut()
        .unwrap()
        .retain(|f| actual.get(f["key"].as_str().unwrap()).is_some());
    if actual.get("opcache.enable").is_none() {
        schema
            .as_array_mut()
            .unwrap()
            .retain(|f| f["group"] != "性能");
    }
    let mut values = serde_json::Map::new();
    for field in schema.as_array().unwrap() {
        let key = field["key"].as_str().unwrap();
        let mut value = parsed
            .get(key)
            .cloned()
            .or_else(|| actual[key].as_str().map(String::from))
            .unwrap_or_else(|| field["default"].as_str().unwrap().into());
        if key == "error_reporting" && value == "32767" {
            value = "E_ALL".into();
        }
        if field["type"] == "select" && value.is_empty() {
            value = field["default"].as_str().unwrap().into();
        }
        values.insert(
            key.into(),
            if field["type"] == "boolean" {
                json!(!["", "0", "off", "false", "no", "none"]
                    .contains(&value.to_ascii_lowercase().as_str()))
            } else {
                json!(value)
            },
        );
    }
    Ok(
        json!({"path":path,"revision":digest(&text),"schema":schema,"values":values,"actual":actual,"actual_source":"当前 CLI 读取值；Web 进程在重启后加载"}),
    )
}
pub fn render_config(original: &str, values: &Value) -> Result<String> {
    let schema = config_schema();
    let input = values.as_object().context("配置值必须为对象")?;
    anyhow::ensure!(
        input.keys().all(|k| schema
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["key"] == k.as_str())),
        "包含不支持的配置字段"
    );
    let original_values = parse_ini(original);
    let mut changes = std::collections::BTreeMap::new();
    for field in schema.as_array().unwrap() {
        let key = field["key"].as_str().unwrap();
        let Some(value) = input.get(key) else {
            continue;
        };
        let kind = field["type"].as_str().unwrap();
        let value = if kind == "boolean" {
            if value.as_bool().context("开关值格式错误")? {
                "1".into()
            } else {
                "0".into()
            }
        } else {
            value
                .as_str()
                .map(String::from)
                .or_else(|| value.as_i64().map(|v| v.to_string()))
                .context("配置值格式错误")?
        };
        anyhow::ensure!(
            !value.contains(['\n', '\r', '\0', '"', ';']),
            "配置值包含无效字符"
        );
        match kind {
            "size" => {
                let valid = value == "-1" && field["unlimited"] == true || {
                    let numeric = value.trim_end_matches(['K', 'k', 'M', 'm', 'G', 'g']);
                    numeric.parse::<u64>().is_ok() && value.len() - numeric.len() <= 1
                };
                anyhow::ensure!(
                    valid,
                    "{} 格式错误，请填写整数或带 K、M、G 的大小",
                    field["label"].as_str().unwrap()
                );
            }
            "number" => {
                let n = value.parse::<i64>().context("请输入整数")?;
                anyhow::ensure!(
                    n >= field["min"].as_i64().unwrap() && n <= field["max"].as_i64().unwrap(),
                    "{} 超出范围",
                    field["label"].as_str().unwrap()
                );
            }
            "select" => {
                anyhow::ensure!(
                    field["options"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|o| o["value"] == value)
                        || original_values.get(key) == Some(&value)
                        || key == "error_reporting" && value.parse::<u32>().is_ok(),
                    "{} 选项无效",
                    field["label"].as_str().unwrap()
                );
            }
            _ => {}
        }
        changes.insert(key.to_string(), value);
    }
    let mut lines = Vec::new();
    let mut found = std::collections::HashSet::new();
    for line in original.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with([';', '#', '[']) {
            if let Some((key, _)) = trimmed.split_once('=') {
                let key = key.trim().to_ascii_lowercase();
                if let Some(value) = changes.get(&key) {
                    lines.push(if key == "error_reporting" {
                        format!("{key} = {value}")
                    } else {
                        format!("{key} = \"{value}\"")
                    });
                    found.insert(key);
                    continue;
                }
            }
        }
        lines.push(line.to_string());
    }
    let pending = changes
        .iter()
        .filter(|(key, _)| !found.contains(*key))
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        lines.push("\n[PHP]".into());
        for (key, value) in pending {
            lines.push(if key == "error_reporting" {
                format!("{key} = {value}")
            } else {
                format!("{key} = \"{value}\"")
            });
        }
    }
    Ok(lines.join("\n") + "\n")
}
pub async fn save_config(s: &State, id: &str, body: &Value) -> Result<Value> {
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目操作正在执行，请稍后修改配置"
    );
    let r = php_runtime(s, id)?;
    let path = config_path(&r).await?;
    let original = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        String::new()
    };
    anyhow::ensure!(
        body["revision"] == digest(&original),
        "配置已被其他操作修改，请重新加载后保存"
    );
    let content = render_config(&original, &body["values"])?;
    let temp = s
        .root
        .join("cache")
        .join(format!("php-check-{}.ini", uuid::Uuid::new_v4()));
    private_file(&temp, content.as_bytes())?;
    let result = Command::new(&r.bin)
        .arg("-c")
        .arg(&temp)
        .args(["-r", "echo 'PQS_CONFIG_OK';"])
        .current_dir(path.parent().context("配置目录无效")?)
        .kill_on_drop(true)
        .output()
        .await;
    let _ = std::fs::remove_file(&temp);
    let output = result?;
    anyhow::ensure!(
        output.status.success() && output.stdout == b"PQS_CONFIG_OK" && output.stderr.is_empty(),
        "PHP 配置校验失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let backup = path.with_extension(format!(
        "ini.backup-{}",
        chrono::Utc::now().format("%Y%m%d%H%M%S")
    ));
    if path.exists() {
        private_file(&backup, original.as_bytes())?;
        s.set_meta(
            &format!("php-config-backup:{id}"),
            &backup.to_string_lossy(),
        )?;
    }
    crate::state::atomic_private_file(&path, content.as_bytes())?;
    for svc in s
        .list::<crate::services::Service>("service")?
        .iter()
        .filter(|svc| svc.runtime_id == id)
    {
        s.set_meta(&format!("config-pending:{}", svc.id), "true")?;
    }
    Ok(json!({"ok":true,"message":"配置已保存，重启关联项目后生效","revision":digest(&content)}))
}
pub async fn extensions(s: &State, id: &str) -> Result<Value> {
    let r = php_runtime(s, id)?;
    let modules = runtime::php_extensions(&r).await?;
    let items=[("bcmath","高精度数学运算"),("curl","网络请求"),("dom","文档对象处理"),("fileinfo","文件类型识别"),("gd","图像与验证码"),("iconv","字符编码转换"),("mbstring","多字节中文字符串"),("mysqli","数据库连接"),("openssl","加密与安全连接"),("pdo_mysql","数据库访问驱动"),("pdo_sqlite","轻量数据库驱动"),("xml","可扩展标记文档"),("zip","压缩文件处理"),("zlib","数据压缩")].into_iter().map(|(name,label)|json!({"name":name,"label":label,"installed":modules.contains(&name.to_string()),"supported":runtime::extensions_repairable(&r.version,&[name.to_string()])})).collect::<Vec<_>>();
    Ok(json!({"items":items,"loaded":modules}))
}
pub async fn install_extension(s: &State, id: &str, name: &str, task: &str) -> Result<()> {
    let r = php_runtime(s, id)?;
    let catalog = extensions(s, id).await?;
    anyhow::ensure!(
        catalog["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == name && x["supported"] == true),
        "当前不支持自动安装此扩展"
    );
    let branch = r.version.split('.').take(2).collect::<Vec<_>>().join(".");
    runtime::ensure_php_extensions(s, task, &branch, &[name.to_string()]).await?;
    Ok(())
}
fn references(s: &State, r: &Runtime, projects: Vec<Project>) -> Vec<String> {
    projects
        .into_iter()
        .filter(|p| {
            let wanted = match r.component.as_str() {
                "php" => Some(p.php.as_str()),
                "nginx" => Some(p.nginx.as_str()),
                "mysql" if p.needs_mysql && p.database_mode != "external" => Some(p.mysql.as_str()),
                "redis" if p.needs_redis => Some(p.redis.as_str()),
                "node" if !p.frontend_path.is_empty() => Some(p.node.as_str()),
                "composer" if p.install_composer => {
                    Some(if crate::detect::version_tuple(&p.php) < (7, 2, 0) {
                        "2.2"
                    } else {
                        "latest"
                    })
                }
                _ => None,
            };
            if let Some(wanted) = wanted {
                if ["running", "app_error"].contains(&p.status.as_str()) {
                    if let Some(actual) = s.meta(&format!("runtime:{}:{}", p.id, r.component)) {
                        return actual == r.id;
                    }
                }
                if let Ok(actual) = runtime::find(s, &r.component, wanted) {
                    return actual.id == r.id;
                }
            }
            match r.component.as_str() {
                "php" => runtime::matches(&r.version, &p.php),
                "nginx" => runtime::matches(&r.version, &p.nginx),
                "mysql" => {
                    p.needs_mysql
                        && p.database_mode != "external"
                        && runtime::matches(&r.version, &p.mysql)
                }
                "node" => !p.frontend_path.is_empty() && runtime::matches(&r.version, &p.node),
                "redis" => p.needs_redis && runtime::matches(&r.version, &p.redis),
                "composer" => p.install_composer,
                _ => false,
            }
        })
        .map(|p| p.name)
        .collect()
}
fn managed_directory(s: &State, r: &Runtime) -> Result<PathBuf> {
    let root = s.root.join("runtimes").canonicalize()?;
    let bin = Path::new(&r.bin).canonicalize()?;
    let relative = bin
        .strip_prefix(&root)
        .context("此运行环境不在软件管理目录，不能删除外部文件")?;
    let first = relative.components().next().context("运行环境路径无效")?;
    let directory = root.join(first.as_os_str());
    anyhow::ensure!(directory != root && directory.is_dir(), "运行环境目录无效");
    Ok(directory)
}
pub fn uninstall_plan(s: &State, id: &str) -> Result<Value> {
    let r = s.get::<Runtime>("runtime", id)?;
    let refs = references(s, &r, s.list("project")?);
    let directory = if r.managed {
        Some(managed_directory(s, &r)?)
    } else {
        None
    };
    Ok(json!({"runtime":r,"directory":directory,"projects":refs,"removes_files":r.managed}))
}
pub async fn uninstall(s: &State, id: &str, body: &Value) -> Result<Value> {
    anyhow::ensure!(body["confirmed"] == true, "请确认卸载");
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目操作正在执行，暂不能卸载环境"
    );
    let plan = uninstall_plan(s, id)?;
    anyhow::ensure!(
        plan["projects"].as_array().unwrap().is_empty(),
        "运行环境被项目引用：{}，请先修改关联项目的版本",
        plan["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("、")
    );
    let r = s.get::<Runtime>("runtime", id)?;
    crate::services::ensure_unused(s, id).await?;
    if r.managed {
        let directory = managed_directory(s, &r)?;
        anyhow::ensure!(
            body["directory"] == directory.to_string_lossy().as_ref(),
            "卸载目录已变化，请重新确认"
        );
        anyhow::ensure!(
            !s.list::<Runtime>("runtime")?
                .iter()
                .any(|other| other.id != r.id && Path::new(&other.bin).starts_with(&directory)),
            "该目录还包含其他已登记环境，请先移除对应登记"
        );
        std::fs::remove_dir_all(directory)?;
    }
    s.delete("runtime", id)?;
    Ok(
        json!({"ok":true,"message":if r.managed{"运行环境已卸载"}else{"外部环境登记已移除，文件保留"}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_preserves_unmanaged_fields() {
        let text =
            "; custom\nmemory_limit=128M\nextension=custom.so\n[Session]\nsession.name=KEEP\n";
        let result =
            render_config(text, &json!({"memory_limit":"512M","display_errors":false})).unwrap();
        assert!(result.contains("extension=custom.so"));
        assert!(result.contains("session.name=KEEP"));
        assert!(result.contains("memory_limit = \"512M\""));
        assert!(result.contains("display_errors = \"0\""));
    }
    #[test]
    fn config_rejects_injection() {
        for value in ["12M\nextension=evil", "12M;bad", "-2", "hello"] {
            assert!(render_config("", &json!({"memory_limit":value})).is_err());
        }
        assert!(render_config("", &json!({"extension":"evil.so"})).is_err());
    }
    #[tokio::test]
    async fn uninstall_preserves_external_files_and_requires_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(tmp.path().join("data"), false).unwrap();
        let binary = tmp.path().join("external");
        std::fs::write(&binary, b"keep").unwrap();
        let r = Runtime {
            id: "external".into(),
            component: "redis".into(),
            version: "7.4.1".into(),
            bin: binary.to_string_lossy().into(),
            source: "external".into(),
            managed: false,
        };
        s.put("runtime", &r.id, &r).unwrap();
        assert!(uninstall(&s, &r.id, &json!({})).await.is_err());
        uninstall(&s, &r.id, &json!({"confirmed":true}))
            .await
            .unwrap();
        assert!(binary.exists());
    }
    #[tokio::test]
    async fn uninstall_removes_only_managed_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(tmp.path().into(), false).unwrap();
        let directory = s.root.join("runtimes/redis-7.4");
        std::fs::create_dir_all(directory.join("bin")).unwrap();
        let binary = directory.join("bin/redis-server");
        std::fs::write(&binary, b"test").unwrap();
        let r = Runtime {
            id: "managed".into(),
            component: "redis".into(),
            version: "7.4.1".into(),
            bin: binary.to_string_lossy().into(),
            source: "test".into(),
            managed: true,
        };
        s.put("runtime", &r.id, &r).unwrap();
        let plan = uninstall_plan(&s, &r.id).unwrap();
        let p = Project {
            id: "project".into(),
            name: "引用项目".into(),
            needs_redis: true,
            ..Default::default()
        };
        s.put("project", &p.id, &p).unwrap();
        assert!(uninstall(
            &s,
            &r.id,
            &json!({"confirmed":true,"directory":plan["directory"]})
        )
        .await
        .is_err());
        s.delete("project", &p.id).unwrap();
        uninstall(
            &s,
            &r.id,
            &json!({"confirmed":true,"directory":plan["directory"]}),
        )
        .await
        .unwrap();
        assert!(!directory.exists());
        assert!(s.root.join("instances").exists());
    }
}

pub async fn rollback_config(s: &State, id: &str) -> Result<Value> {
    let _guard = s.installation.lock().await;
    anyhow::ensure!(
        s.operations.lock().await.is_empty(),
        "项目或服务正在执行操作"
    );
    let r = php_runtime(s, id)?;
    let path = config_path(&r).await?;
    let backup = s
        .meta(&format!("php-config-backup:{id}"))
        .context("暂无配置备份")?;
    let file = Path::new(&backup);
    anyhow::ensure!(file.parent() == path.parent(), "备份目录无效");
    crate::state::atomic_private_file(&path, &std::fs::read(file)?)?;
    for svc in s
        .list::<crate::services::Service>("service")?
        .iter()
        .filter(|svc| svc.runtime_id == id)
    {
        s.set_meta(&format!("config-pending:{}", svc.id), "true")?;
    }
    Ok(json!({"ok":true,"message":"PHP 配置已恢复，重启关联服务后生效"}))
}
