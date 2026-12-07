use crate::{
    models::Project,
    runtime,
    state::{private_file, State},
};
use anyhow::Result;
use serde_json::{json, Value};
pub fn default_rule(framework: &str) -> String {
    match framework {
        "ThinkPHP" => "try_files $uri $uri/ /index.php?s=$uri&$query_string;",
        "原生 PHP" => "try_files $uri $uri/ /index.php?$query_string;",
        "无重写" => "try_files $uri $uri/ =404;",
        _ => "try_files $uri $uri/ /index.php?$query_string;",
    }
    .into()
}
pub fn rules(p: &Project) -> String {
    p.rewrite_rules
        .clone()
        .unwrap_or_else(|| default_rule(&p.framework))
}
pub fn templates() -> Value {
    json!(["原生 PHP","ThinkPHP","Laravel","Symfony","Yii","Yii2","CodeIgniter","CakePHP","Laminas","Mezzio","Slim","WordPress","Drupal","Joomla","无重写"].map(|name|json!({"name":name,"rules":default_rule(name),"version":"1","scope":if name=="ThinkPHP"{"查询参数路由；项目变体需自行校验"}else{"标准 index.php 入口；项目变体需自行校验"}})))
}
pub fn validate(p: &Project) -> Result<()> {
    let text = rules(p);
    anyhow::ensure!(
        text.len() <= 16384 && !text.contains(['\0', '{', '}']),
        "伪静态仅允许当前路由内的指令，不能新增配置块"
    );
    let clean = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for line in clean.split(';').map(str::trim).filter(|l| !l.is_empty()) {
        let op = line.split_whitespace().next().unwrap_or("");
        anyhow::ensure!(
            ["try_files", "rewrite", "set", "return", "break"].contains(&op),
            "伪静态不允许指令：{op}"
        );
        anyhow::ensure!(
            !line.contains("$document_root") && !line.contains("$request_filename"),
            "不能通过伪静态改变文件访问边界"
        );
    }
    anyhow::ensure!(
        clean.trim().is_empty() || clean.trim().ends_with(';'),
        "每条伪静态规则必须以分号结束"
    );
    Ok(())
}
pub async fn check(s: &State, id: &str, body: &Value) -> Result<Value> {
    let mut p = s.get::<Project>("project", id)?;
    p.framework = body["framework"].as_str().unwrap_or(&p.framework).into();
    p.rewrite_rules = body["rules"].as_str().map(String::from);
    validate(&p)?;
    let r = runtime::find(s, "nginx", &p.nginx)?;
    let dir = s
        .root
        .join("cache")
        .join(format!("rewrite-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let config = crate::projects::nginx_config(&p, &dir, 9000, None);
    let path = dir.join("nginx.conf");
    private_file(&path, config.as_bytes())?;
    let result = tokio::process::Command::new(r.bin)
        .args(["-t", "-p"])
        .arg(format!("{}/", dir.display()))
        .arg("-c")
        .arg(&path)
        .kill_on_drop(true)
        .output()
        .await;
    let _ = std::fs::remove_dir_all(&dir);
    let out = result?;
    anyhow::ensure!(
        out.status.success(),
        "伪静态校验失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(json!({"ok":true,"preview":config,"message":"伪静态校验通过"}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_rules() {
        let mut p = Project::default();
        p.framework = "ThinkPHP".into();
        assert!(rules(&p).contains("s=$uri"));
        p.rewrite_rules = Some("} location / {".into());
        assert!(validate(&p).is_err());
        p.rewrite_rules = Some("include /tmp/evil;".into());
        assert!(validate(&p).is_err());
    }
}

pub async fn save(s: &State, id: &str, body: &Value) -> Result<Value> {
    let _guard = s.installation.lock().await;
    anyhow::ensure!(s.operations.lock().await.is_empty(), "项目或服务正在操作");
    let mut p = s.get::<Project>("project", id)?;
    let old = p.rewrite_rules.clone();
    p.rewrite_rules = body["rules"].as_str().map(String::from);
    validate(&p)?;
    let dir = s.root.join("instances").join(id);
    let config = dir.join("nginx.conf");
    if config.is_file() {
        let original = std::fs::read_to_string(&config)?;
        let upstream = s
            .meta(&format!("upstream:{id}"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(9000);
        let cert = s
            .get::<crate::models::Certificate>("certificate", id)
            .ok()
            .filter(|c| p.ssl && c.domain == p.domain);
        let content = crate::projects::nginx_config(
            &p,
            &dir,
            upstream,
            cert.as_ref()
                .map(|c| (c.cert_file.as_str(), c.key_file.as_str())),
        );
        crate::state::atomic_private_file(&config, content.as_bytes())?;
        crate::services::apply_project(s, &p, "nginx", &config)?;
        let r = runtime::find(s, "nginx", &p.nginx)?;
        let mut cmd = tokio::process::Command::new(&r.bin);
        cmd.args(["-t", "-p"])
            .arg(format!("{}/", dir.display()))
            .arg("-c")
            .arg(&config);
        let output = cmd.kill_on_drop(true).output().await?;
        if !output.status.success() {
            crate::state::atomic_private_file(&config, original.as_bytes())?;
            anyhow::bail!(
                "伪静态校验失败：{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        if ["running", "app_error"].contains(&p.status.as_str()) {
            let output = tokio::process::Command::new(r.bin)
                .args(["-s", "reload", "-p"])
                .arg(format!("{}/", dir.display()))
                .arg("-c")
                .arg(&config)
                .kill_on_drop(true)
                .output()
                .await?;
            if !output.status.success() {
                crate::state::atomic_private_file(&config, original.as_bytes())?;
                anyhow::bail!(
                    "重载失败，已恢复原配置：{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
    s.set_meta(&format!("rewrite-backup:{id}"), &json!(old).to_string())?;
    s.put("project", id, &p)?;
    Ok(json!({"ok":true,"message":"伪静态已保存，运行中的站点已重载","project":p}))
}
