use crate::{
    models::*,
    state::{private_file, State},
};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

async fn lego(s: &State, task: &str) -> Result<PathBuf> {
    let bin = s.root.join("runtimes/lego/lego");
    if bin.is_file() {
        return Ok(bin);
    }
    let _guard = s.installation.lock().await;
    if bin.is_file() {
        return Ok(bin);
    }
    let release: serde_json::Value = s
        .http
        .get("https://api.github.com/repos/go-acme/lego/releases/latest")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let target = format!(
        "_{}_{}.tar.gz",
        if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(windows) {
            "windows"
        } else {
            "linux"
        },
        if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        }
    );
    let assets = release["assets"]
        .as_array()
        .context("官方 lego 发行包缺少 assets")?;
    let asset = assets
        .iter()
        .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(&target)))
        .context("没有匹配的官方 ACME 客户端")?;
    let checksum = assets
        .iter()
        .find(|a| a["name"].as_str().is_some_and(|n| n.contains("checksums")))
        .context("官方 ACME 客户端缺少校验清单")?;
    let sums = s
        .http
        .get(checksum["browser_download_url"].as_str().unwrap())
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let name = asset["name"].as_str().unwrap();
    let sha = sums
        .lines()
        .find(|l| l.ends_with(name))
        .and_then(|l| l.split_whitespace().next())
        .context("校验清单未包含目标文件")?;
    let archive = s.root.join("cache/lego.tar.gz");
    crate::runtime::download(
        s,
        task,
        asset["browser_download_url"].as_str().unwrap(),
        &archive,
        Some(sha),
    )
    .await?;
    let dir = s.root.join("runtimes/lego");
    crate::runtime::unpack(&archive, &dir)?;
    anyhow::ensure!(bin.is_file(), "ACME 客户端解压失败");
    Ok(bin)
}
pub async fn issue(s: &State, p: &Project, task: &str, _renewing: bool) -> Result<()> {
    anyhow::ensure!(
        !p.domain.is_empty() && p.domain.contains('.'),
        "请配置可验证的真实域名"
    );
    anyhow::ensure!(p.email.contains('@'), "请设置 ACME 联系邮箱");
    let bin = lego(s, task).await?;
    let dir = s.root.join("instances").join(&p.id);
    std::fs::create_dir_all(dir.join("challenge"))?;
    let acme = s.root.join("certificates").join(&p.id);
    let mut args = vec![
        "run".into(),
        "--path".into(),
        acme.to_string_lossy().into(),
        "--email".into(),
        p.email.clone(),
        "--domains".into(),
        p.domain.clone(),
        "--accept-tos".into(),
        "--http".into(),
        "--http.webroot".into(),
        dir.join("challenge").to_string_lossy().into(),
    ];
    let mut env = vec![];
    if p.ca == "zerossl" {
        let kid = s.secret("zerossl-kid")?;
        let hmac = s.secret("zerossl-hmac")?;
        anyhow::ensure!(!kid.is_empty() && !hmac.is_empty(), "缺少 ZeroSSL EAB 配置");
        args.extend([
            "--server".into(),
            "https://acme.zerossl.com/v2/DV90".into(),
            "--eab".into(),
        ]);
        env.extend([("LEGO_EAB_KID".into(), kid), ("LEGO_EAB_HMAC".into(), hmac)]);
    }
    crate::runtime::run(s, task, &bin, &args, None, &env).await?;
    let cert = acme.join("certificates").join(format!("{}.crt", p.domain));
    let key = acme.join("certificates").join(format!("{}.key", p.domain));
    anyhow::ensure!(cert.is_file() && key.is_file(), "未生成证书或私钥");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))?;
    }
    let out = tokio::process::Command::new("openssl")
        .args(["x509", "-enddate", "-noout", "-in"])
        .arg(&cert)
        .output()
        .await?;
    anyhow::ensure!(out.status.success(), "证书有效期解析失败");
    let expires = String::from_utf8_lossy(&out.stdout)
        .trim()
        .strip_prefix("notAfter=")
        .map(String::from);
    let mut c = Certificate {
        id: p.id.clone(),
        project_id: p.id.clone(),
        domain: p.domain.clone(),
        ca: p.ca.clone(),
        status: "issued_not_deployed".into(),
        expires_at: expires,
        last_error: None,
        cert_file: cert.to_string_lossy().into(),
        key_file: key.to_string_lossy().into(),
    };
    s.put("certificate", &c.id, &c)?;
    let j = Job {
        id: format!("ssl-{}", p.id),
        name: format!("{} · SSL 续期", p.name),
        kind: "ssl".into(),
        project_id: p.id.clone(),
        cron: format!("{} */12 * * *", (p.id.as_bytes()[0] as u32) % 60),
        system: true,
        timeout: 3600,
        ..Default::default()
    };
    let mut j = crate::jobs::save(s, j)?;
    j.system = true;
    s.put("job", &j.id, &j)?;
    s.log(task, "证书已签发，开始配置 HTTPS 并检查线上证书");
    match deploy(s, p, &c, task).await {
        Ok(()) => {
            c.status = "deployed".into();
            s.put("certificate", &c.id, &c)?;
            s.log(task, "HTTPS 已部署并通过 TLS 握手验证，自动续期已启用");
            Ok(())
        }
        Err(e) => {
            c.last_error = Some(format!("{e:#}"));
            s.put("certificate", &c.id, &c)?;
            Err(e)
        }
    }
}
pub async fn renew(s: &State, p: &Project, task: &str) -> Result<()> {
    issue(s, p, task, true).await
}

async fn deploy(s: &State, p: &Project, c: &Certificate, task: &str) -> Result<()> {
    let dir = s.root.join("instances").join(&p.id);
    let config = dir.join("nginx.conf");
    let old = std::fs::read(&config).context("项目尚未启动，证书保留待部署")?;
    let mut updated = p.clone();
    if updated.port == 80 {
        updated.port = 443;
    }
    let upstream = s
        .meta(&format!("upstream:{}", p.id))
        .and_then(|p| p.parse::<u16>().ok())
        .context("缺少 PHP 上游端口")?;
    let new =
        crate::projects::nginx_config(&updated, &dir, upstream, Some((&c.cert_file, &c.key_file)));
    private_file(&config, new.as_bytes())?;
    let nginx = crate::runtime::find(s, "nginx", &p.nginx)?;
    let args = vec![
        "-p".into(),
        format!("{}/", dir.display()),
        "-c".into(),
        config.to_string_lossy().into(),
    ];
    let result: Result<()> = async {
        let mut test = vec!["-t".into()];
        test.extend(args.clone());
        crate::runtime::run(s, task, Path::new(&nginx.bin), &test, Some(&dir), &[]).await?;
        let mut reload = vec!["-s".into(), "reload".into()];
        reload.extend(args.clone());
        crate::runtime::run(s, task, Path::new(&nginx.bin), &reload, Some(&dir), &[]).await?;
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .resolve(
                &p.domain,
                std::net::SocketAddr::from(([127, 0, 0, 1], updated.port)),
            )
            .build()?;
        client
            .get(format!("https://{}:{}/", p.domain, updated.port))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .context("HTTPS 握手失败，不能标记部署成功")?;
        Ok(())
    }
    .await;
    if result.is_err() {
        private_file(&config, &old)?;
        let mut reload = vec!["-s".into(), "reload".into()];
        reload.extend(args);
        let _ = crate::runtime::run(s, task, Path::new(&nginx.bin), &reload, Some(&dir), &[]).await;
    } else {
        s.put("project", &updated.id, &updated)?;
    }
    result
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    #[ignore = "downloads the official ACME client; run explicitly for release verification"]
    async fn install_lego_cli() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.pqs-test/lego-client");
        let s = crate::state::Inner::open(root, false).unwrap();
        let t = s.task("ACME client verification", "test").unwrap();
        let bin = super::lego(&s, &t.id).await.unwrap();
        let out = tokio::process::Command::new(&bin)
            .arg("--version")
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        println!("{}", String::from_utf8_lossy(&out.stdout));
        let help = tokio::process::Command::new(&bin)
            .args(["run", "--help"])
            .output()
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&help.stdout);
        assert!(text.contains("--http"));
        assert!(text.contains("--eab"));
    }
}
