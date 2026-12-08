use crate::{detect::version_tuple, models::Runtime, state::State};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{io::AsyncWriteExt, process::Command};

pub fn catalog() -> Value {
    json!({"node":["24","22","20"],"php":["8.6","8.5","8.4","8.3","8.2","8.1","8.0","7.4","7.3","7.2","7.1","7.0","5.6"],"nginx":["stable","mainline","1.28","1.26","1.24"],"mysql":["26.10","9.7","8.4","8.0","5.7"],"redis":["8.12","8.2","8.0","7.4","7.2","7.0","6.2","6.0","5.0"],"composer":["latest","2.2"],"platform":std::env::consts::OS,"arch":std::env::consts::ARCH})
}
pub fn node_npm_cli(bin: &Path) -> Option<PathBuf> {
    let bin = bin.canonicalize().ok()?;
    let folder = bin.parent()?;
    let prefix = if cfg!(windows) {
        folder
    } else {
        folder.parent()?
    };
    [
        prefix.join("lib/node_modules/npm/bin/npm-cli.js"),
        prefix.join("node_modules/npm/bin/npm-cli.js"),
        prefix.join("share/nodejs/npm/bin/npm-cli.js"),
        folder.join("npm").canonicalize().unwrap_or_default(),
    ]
    .into_iter()
    .find(|p| p.is_file() && p.file_name().is_some_and(|n| n == "npm-cli.js"))
}
pub async fn discover(s: &State) -> Result<Vec<Runtime>> {
    let mut existing = s.list::<Runtime>("runtime")?;
    // Externally detected programs remain external; installing does not replace them.
    for component in ["php", "nginx", "mysql", "redis", "node"] {
        let binary = match component {
            "redis" => "redis-server",
            "mysql" => "mysqld",
            _ => component,
        };
        let mut candidates: Vec<PathBuf> =
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .map(|p| p.join(binary))
                .collect();
        candidates.extend(
            [
                format!("/opt/homebrew/bin/{binary}"),
                format!("/usr/local/bin/{binary}"),
                format!("/usr/sbin/{binary}"),
                format!("/usr/bin/{binary}"),
                format!("/usr/local/mysql/bin/{binary}"),
            ]
            .into_iter()
            .map(PathBuf::from),
        );
        for bin in candidates {
            if !bin.is_file()
                || (component == "node" && node_npm_cli(&bin).is_none())
                || existing.iter().any(|r| r.bin == bin.to_string_lossy())
            {
                continue;
            }
            let arg = if component == "nginx" {
                "-v"
            } else {
                "--version"
            };
            if let Ok(Ok(out)) = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                Command::new(&bin).arg(arg).kill_on_drop(true).output(),
            )
            .await
            {
                let text = format!(
                    "{} {}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                if let Some(version) = parse_version(&text) {
                    let r = Runtime {
                        id: format!("external-{component}-{version}"),
                        component: component.into(),
                        version,
                        bin: bin.to_string_lossy().into(),
                        source: "本机已有环境".into(),
                        managed: false,
                    };
                    s.put("runtime", &r.id, &r)?;
                    existing.push(r);
                    break;
                }
            }
        }
    }
    Ok(existing
        .into_iter()
        .filter(|r| {
            Path::new(&r.bin).is_file()
                && (r.component != "node" || node_npm_cli(Path::new(&r.bin)).is_some())
        })
        .collect())
}
pub fn parse_version(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|v| v.split('.').count() >= 3 && v.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(|v| v.trim_end_matches('.').to_string())
}
pub fn matches(actual: &str, wanted: &str) -> bool {
    if wanted == "stable" {
        return version_tuple(actual).1 % 2 == 0;
    }
    if wanted == "mainline" {
        return version_tuple(actual).1 % 2 == 1;
    }
    wanted == "latest" || actual == wanted || actual.starts_with(&format!("{wanted}."))
}
pub fn find(s: &State, component: &str, version: &str) -> Result<Runtime> {
    let mut runtimes = s.list::<Runtime>("runtime")?;
    runtimes.sort_by_key(|r| (!r.managed, std::cmp::Reverse(version_tuple(&r.version))));
    runtimes
        .into_iter()
        .find(|r| {
            r.component == component
                && matches(&r.version, version)
                && Path::new(&r.bin).is_file()
                && (component != "node" || node_npm_cli(Path::new(&r.bin)).is_some())
        })
        .context(format!("缺少 {component} {version}"))
}

pub async fn run(
    s: &State,
    task: &str,
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    env: &[(String, String)],
) -> Result<()> {
    let mut hide = false;
    let safe_args = args
        .iter()
        .map(|arg| {
            if hide {
                hide = false;
                return "[已隐藏]".to_string();
            }
            let key = arg.to_ascii_lowercase();
            if ["--password", "--token", "--secret", "--hmac", "--kid"].contains(&key.as_str()) {
                hide = true;
                return arg.clone();
            }
            if ["password=", "token=", "secret=", "hmac="]
                .iter()
                .any(|k| key.contains(k))
            {
                return format!("{}=[已隐藏]", arg.split('=').next().unwrap_or("凭据"));
            }
            arg.clone()
        })
        .collect::<Vec<_>>();
    s.log(
        task,
        &format!(
            "执行 {} {}",
            program.file_name().unwrap_or_default().to_string_lossy(),
            safe_args.join(" ")
        ),
    );
    let path = s.root.join("logs").join(format!("{task}.log"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file.try_clone()?))
        .stderr(Stdio::from(file))
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut process = crate::state::OwnedProcess::new(cmd.spawn()?);
    let result = tokio::time::timeout(std::time::Duration::from_secs(3600), process.wait())
        .await
        .context("操作超过 60 分钟，已终止")??;
    anyhow::ensure!(
        result.success(),
        "{} 执行失败（{}），详见任务输出",
        program.display(),
        result
    );
    Ok(())
}
pub async fn download(
    s: &State,
    task: &str,
    url: &str,
    path: &Path,
    expected: Option<&str>,
) -> Result<String> {
    use std::io::Read;
    anyhow::ensure!(url.starts_with("https://"), "下载必须使用 HTTPS");
    s.log(task, &format!("下载 {url}"));
    let partial = path.with_extension("part");
    let mut completed = false;
    let mut last_error = String::new();
    for attempt in 0..5 {
        let offset = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
        let mut request = s.http.get(url);
        if offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let response = request.send().await;
        let mut response = match response {
            Ok(r) => r.error_for_status()?,
            Err(e) => {
                last_error = e.to_string();
                s.log(task, "连接中断，正在重试");
                tokio::time::sleep(std::time::Duration::from_secs(1 + attempt)).await;
                continue;
            }
        };
        let resume = offset > 0 && response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        let mut size = if resume { offset } else { 0 };
        let total = if resume {
            response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.rsplit('/').next())
                .and_then(|h| h.parse::<u64>().ok())
        } else {
            response.content_length()
        };
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resume)
            .truncate(!resume)
            .open(&partial)
            .await?;
        let mut last_progress = std::time::Instant::now();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    size += chunk.len() as u64;
                    anyhow::ensure!(size < 4 * 1024 * 1024 * 1024u64, "下载超出 4 GB 限制");
                    file.write_all(&chunk).await?;
                    if last_progress.elapsed().as_secs() >= 2 {
                        s.log(
                            task,
                            &if let Some(total) = total {
                                format!(
                                    "下载进度 {:.1}% · {} / {} MB",
                                    size as f64 / total.max(1) as f64 * 100.0,
                                    size / 1048576,
                                    total / 1048576
                                )
                            } else {
                                format!("已下载 {} MB", size / 1048576)
                            },
                        );
                        last_progress = std::time::Instant::now();
                    }
                }
                Ok(None) => {
                    completed = total.is_none_or(|n| n == size);
                    break;
                }
                Err(e) => {
                    last_error = e.to_string();
                    completed = total == Some(size);
                    break;
                }
            }
        }
        file.flush().await?;
        drop(file);
        if completed {
            break;
        }
        s.log(
            task,
            &format!("下载中断，已保存 {} MB，正在断点重试", size / 1024 / 1024),
        );
        tokio::time::sleep(std::time::Duration::from_secs(1 + attempt)).await;
    }
    anyhow::ensure!(completed, "下载多次重试失败：{last_error}");
    let mut hash = Sha256::new();
    let mut input = std::fs::File::open(&partial)?;
    let mut buffer = [0u8; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let actual = hex::encode(hash.finalize());
    if let Some(expected) = expected {
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = std::fs::remove_file(&partial);
        }
        anyhow::ensure!(
            actual.eq_ignore_ascii_case(expected.trim()),
            "下载摘要校验失败：期望 {expected}，实际 {actual}"
        )
    }
    let size = std::fs::metadata(&partial)?.len();
    std::fs::rename(&partial, path)?;
    s.log(
        task,
        &format!("下载完成 · {} MB · SHA256 {actual}", size / 1024 / 1024),
    );
    Ok(actual)
}
pub fn unpack(archive: &Path, target: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(target)?;
    use std::io::Read;
    let mut magic = [0u8; 6];
    std::fs::File::open(archive)?.read_exact(&mut magic)?;
    let reader: Box<dyn Read> = if magic.starts_with(&[0xfd, 0x37, 0x7a, 0x58, 0x5a]) {
        Box::new(xz2::read::XzDecoder::new(std::fs::File::open(archive)?))
    } else {
        Box::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?))
    };
    let mut tar = tar::Archive::new(reader);
    let mut total = 0u64;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        anyhow::ensure!(
            !path.is_absolute()
                && !path.components().any(|c| matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )),
            "压缩包路径越界"
        );
        let ty = entry.header().entry_type();
        if ty.is_pax_global_extensions() || ty.is_pax_local_extensions() {
            continue;
        }
        if ty.is_symlink() || ty.is_hard_link() {
            let link = entry.link_name()?.context("链接目标为空")?.into_owned();
            anyhow::ensure!(
                !link.components().any(|c| matches!(
                    c,
                    std::path::Component::RootDir | std::path::Component::Prefix(_)
                )),
                "链接目标越界"
            );
            let combined = if ty.is_symlink() {
                path.parent().unwrap_or(Path::new("")).join(&link)
            } else {
                link
            };
            let mut depth = 0i32;
            for c in combined.components() {
                match c {
                    std::path::Component::Normal(_) => depth += 1,
                    std::path::Component::ParentDir => depth -= 1,
                    _ => {}
                }
                anyhow::ensure!(depth >= 0, "链接目标越界");
            }
        } else {
            anyhow::ensure!(ty.is_file() || ty.is_dir(), "拒绝特殊文件类型 {:?}", ty);
        }
        total += entry.size();
        anyhow::ensure!(total < 8 * 1024 * 1024 * 1024u64, "解压大小超限");
        anyhow::ensure!(entry.unpack_in(target)?, "解压路径越界");
    }
    let dirs = std::fs::read_dir(target)?
        .filter_map(|x| x.ok())
        .filter(|x| x.path().is_dir())
        .map(|x| x.path())
        .collect::<Vec<_>>();
    if dirs.len() == 1 {
        Ok(dirs[0].clone())
    } else {
        Ok(target.to_path_buf())
    }
}
async fn source(
    s: &State,
    task: &str,
    url: &str,
    sha: Option<&str>,
    dir: &Path,
) -> Result<PathBuf> {
    let archive = dir.with_extension("tar.gz");
    download(s, task, url, &archive, sha).await?;
    let dest = dir.to_path_buf();
    tokio::task::spawn_blocking(move || unpack(&archive, &dest)).await?
}
fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

async fn php_release(s: &State, branch: &str) -> Result<(String, String, String)> {
    let j: Value = s
        .http
        .get(format!(
            "https://www.php.net/releases/index.php?json&version={branch}&max=1"
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let (version, release) = j
        .as_object()
        .and_then(|m| {
            m.iter()
                .find(|(k, v)| k.starts_with(&format!("{branch}.")) && v["source"].is_array())
        })
        .context("官方没有返回该 PHP 分支的正式发行包")?;
    let src = release["source"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| {
            x["filename"]
                .as_str()
                .is_some_and(|n| n.ends_with(".tar.gz"))
        })
        .context("官方发行包缺少 tar.gz")?;
    Ok((
        version.clone(),
        format!(
            "https://www.php.net/distributions/{}",
            src["filename"].as_str().unwrap()
        ),
        src["sha256"]
            .as_str()
            .context("官方发行包缺少 SHA256")?
            .into(),
    ))
}
pub async fn php_extensions(php: &Runtime) -> Result<Vec<String>> {
    let output = Command::new(&php.bin)
        .arg("-m")
        .kill_on_drop(true)
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "无法读取 PHP 扩展列表：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !s.starts_with('['))
        .collect())
}
pub fn extensions_repairable(branch: &str, missing: &[String]) -> bool {
    version_tuple(branch) >= (7, 4, 0)
        && missing.iter().all(|e| {
            [
                "bcmath",
                "ctype",
                "curl",
                "dom",
                "fileinfo",
                "filter",
                "gd",
                "iconv",
                "json",
                "libxml",
                "mbstring",
                "mysqli",
                "openssl",
                "pdo",
                "pdo_mysql",
                "pdo_sqlite",
                "phar",
                "session",
                "simplexml",
                "sqlite3",
                "tokenizer",
                "xml",
                "xmlreader",
                "xmlwriter",
                "zip",
                "zlib",
            ]
            .contains(&e.as_str())
        })
}
pub async fn ensure_php_extensions(
    s: &State,
    task: &str,
    branch: &str,
    required: &[String],
) -> Result<Runtime> {
    let php = find(s, "php", branch)?;
    let modules = php_extensions(&php).await?;
    let missing = required
        .iter()
        .filter(|e| !modules.contains(&e.to_ascii_lowercase()))
        .cloned()
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(php);
    }
    anyhow::ensure!(
        extensions_repairable(branch, &missing),
        "缺少 PHP 扩展：{}；当前自动安装不支持这些扩展，请选择已启用扩展的 PHP 环境",
        missing.join("、")
    );
    s.log(
        task,
        &format!(
            "补齐 PHP 扩展：{}；安装独立完整环境，保留原环境",
            missing.join("、")
        ),
    );
    let php = install_inner(s, task, "php", branch, true).await?;
    let modules = php_extensions(&php).await?;
    let missing = required
        .iter()
        .filter(|e| !modules.contains(&e.to_ascii_lowercase()))
        .cloned()
        .collect::<Vec<_>>();
    anyhow::ensure!(
        missing.is_empty(),
        "PHP 安装后仍缺少扩展：{}",
        missing.join("、")
    );
    Ok(php)
}
pub async fn install(s: &State, task: &str, component: &str, branch: &str) -> Result<Runtime> {
    install_inner(s, task, component, branch, false).await
}
async fn install_inner(
    s: &State,
    task: &str,
    component: &str,
    branch: &str,
    repair: bool,
) -> Result<Runtime> {
    let _guard = s.installation.lock().await;
    if !repair {
        if let Ok(r) = find(s, component, branch) {
            return Ok(r);
        }
    }
    let catalog = catalog();
    anyhow::ensure!(
        catalog[component]
            .as_array()
            .is_some_and(|v| v.iter().any(|v| v.as_str() == Some(branch))),
        "未知组件或版本"
    );
    let scratch = s.root.join("cache").join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&scratch)?;
    let prefix = s.root.join("runtimes").join(
        if component == "php" && version_tuple(branch) >= (7, 4, 0) {
            format!("php-{branch}-full-v1")
        } else {
            format!("{component}-{branch}")
        },
    );
    let jobs = std::thread::available_parallelism()
        .map(|x| x.get().min(8))
        .unwrap_or(2)
        .to_string();
    let result: Result<Runtime> = async {
        if cfg!(windows) && component != "composer" && component != "node" {
            return install_windows(s, task, component, branch, &prefix, &scratch).await;
        }
        let (version, bin, origin) = match component {
            "node" => install_node(s, task, branch, &prefix, &scratch).await?,
            "php" => {
                let (version, url, sha) = php_release(s, branch).await?;
                let src = source(s, task, &url, Some(&sha), &scratch.join("php")).await?;
                s.log(
                    task,
                    "从 PHP 官方源码构建；需要 Xcode Command Line Tools 或 Linux C 编译工具链",
                );
                let mut configure = args(&[
                    "--disable-all",
                    "--enable-cli",
                    "--enable-cgi",
                    "--enable-fpm",
                    "--enable-session",
                    "--enable-tokenizer",
                    "--enable-filter",
                    "--enable-ctype",
                    "--enable-pdo",
                    "--with-pdo-mysql=mysqlnd",
                    "--with-mysqli=mysqlnd",
                    "--enable-mysqlnd",
                    "--enable-bcmath",
                    "--enable-fileinfo",
                    "--enable-phar",
                    "--enable-mbstring",
                    "--disable-mbregex",
                    "--without-pear",
                ]);
                configure.push(format!("--prefix={}", prefix.display()));
                let env = if version_tuple(branch) >= (7, 4, 0) {
                    let env = build_dependencies(s, task).await?;
                    build_php_image_dependencies(s, task, &env).await?;
                    configure.push(format!(
                        "--with-iconv={}",
                        s.root.join("toolchain/deps").display()
                    ));
                    configure.extend(args(&[
                        "--with-zlib",
                        "--enable-gd",
                        "--with-jpeg",
                        "--with-freetype",
                        "--with-zip",
                        "--with-openssl",
                        "--with-curl",
                        "--with-libxml",
                        "--enable-dom",
                        "--enable-simplexml",
                        "--enable-xml",
                        "--enable-xmlreader",
                        "--enable-xmlwriter",
                        "--enable-opcache",
                        "--with-sqlite3",
                        "--with-pdo-sqlite",
                    ]));
                    env
                } else {
                    configure.extend(args(&[
                        "--disable-libxml",
                        "--without-sqlite3",
                        "--without-pdo-sqlite",
                        "--enable-json",
                        "--enable-hash",
                    ]));
                    vec![]
                };
                run(
                    s,
                    task,
                    &src.join("configure"),
                    &configure,
                    Some(&src),
                    &env,
                )
                .await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &["-j".into(), jobs.clone()],
                    Some(&src),
                    &env,
                )
                .await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &args(&["install"]),
                    Some(&src),
                    &env,
                )
                .await?;
                let ini = prefix.join("lib/php.ini");
                private_ini(&ini)?;
                (version, prefix.join("bin/php"), url)
            }
            "nginx" => {
                let page = s
                    .http
                    .get("https://nginx.org/en/download.html")
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await?;
                let mut versions = page
                    .split("nginx-")
                    .filter_map(|p| p.split_once(".tar.gz").map(|(v, _)| v))
                    .filter(|v| v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
                    .map(String::from)
                    .collect::<Vec<_>>();
                versions.sort_by_key(|v| std::cmp::Reverse(version_tuple(v)));
                versions.dedup();
                let version = versions
                    .iter()
                    .find(|v| {
                        if branch == "stable" {
                            version_tuple(v).1 % 2 == 0
                        } else if branch == "mainline" {
                            version_tuple(v).1 % 2 == 1
                        } else {
                            matches(v, branch)
                        }
                    })
                    .context("官方未提供所选 Nginx 版本")?
                    .clone();
                let url = format!("https://nginx.org/download/nginx-{version}.tar.gz");
                let src = source(s, task, &url, None, &scratch.join("nginx")).await?;
                // HTTPS is enabled when an OpenSSL toolchain is present; otherwise expose the limitation.
                let deps = build_dependencies(s, task).await?;
                let pc = github_source(
                    s,
                    task,
                    "PCRE2Project/pcre2",
                    "pcre2-",
                    &scratch.join("pcre"),
                )
                .await?;
                let dp = s.root.join("toolchain/deps");
                let cfg = vec![
                    format!("--prefix={}", prefix.display()),
                    "--without-http_gzip_module".into(),
                    "--with-http_ssl_module".into(),
                    format!("--with-pcre={}", pc.display()),
                    format!("--with-cc-opt=-I{}", dp.join("include").display()),
                    format!("--with-ld-opt=-L{}", dp.join("lib").display()),
                ];
                run(s, task, &src.join("configure"), &cfg, Some(&src), &deps).await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &["-j".into(), jobs.clone()],
                    Some(&src),
                    &[],
                )
                .await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &args(&["install"]),
                    Some(&src),
                    &[],
                )
                .await?;
                (version, prefix.join("sbin/nginx"), url)
            }
            "redis" => {
                let page = s
                    .http
                    .get("https://download.redis.io/releases/")
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await?;
                let mut versions = page
                    .split("redis-")
                    .filter_map(|p| p.split_once(".tar.gz").map(|(v, _)| v))
                    .filter(|v| {
                        v.bytes().all(|b| b.is_ascii_digit() || b == b'.') && matches(v, branch)
                    })
                    .map(String::from)
                    .collect::<Vec<_>>();
                versions.sort_by_key(|v| std::cmp::Reverse(version_tuple(v)));
                let version = versions
                    .first()
                    .context("官方未提供所选 Redis 版本")?
                    .clone();
                let url = format!("https://download.redis.io/releases/redis-{version}.tar.gz");
                let src = source(s, task, &url, None, &scratch.join("redis")).await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &["-j".into(), jobs.clone(), "BUILD_TLS=no".into()],
                    Some(&src),
                    &[],
                )
                .await?;
                run(
                    s,
                    task,
                    Path::new("make"),
                    &["install".into(), format!("PREFIX={}", prefix.display())],
                    Some(&src),
                    &[],
                )
                .await?;
                (version, prefix.join("bin/redis-server"), url)
            }
            "mysql" => install_mysql(s, task, branch, &prefix, &scratch).await?,
            "composer" => {
                std::fs::create_dir_all(prefix.join("bin"))?;
                let url = if branch == "2.2" {
                    "https://getcomposer.org/download/latest-2.2.x/composer.phar"
                } else {
                    "https://getcomposer.org/composer-stable.phar"
                };
                let sha = s
                    .http
                    .get(format!("{url}.sha256sum"))
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await?;
                let sha = sha.split_whitespace().next().context("Composer 摘要为空")?;
                download(s, task, url, &prefix.join("bin/composer.phar"), Some(sha)).await?;
                (branch.into(), prefix.join("bin/composer.phar"), url.into())
            }
            _ => unreachable!(),
        };
        anyhow::ensure!(bin.is_file(), "安装未生成可执行文件");
        let r = Runtime {
            id: format!("{component}-{version}"),
            component: component.into(),
            version,
            bin: bin.to_string_lossy().into(),
            source: format!("官方来源 · {origin}"),
            managed: true,
        };
        s.put("runtime", &r.id, &r)?;
        s.log(task, "环境安装完成");
        Ok(r)
    }
    .await;
    if result.is_ok() {
        let _ = std::fs::remove_dir_all(scratch);
    }
    result
}

fn private_ini(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    let mut text="[PHP]\ndate.timezone=Asia/Shanghai\nmemory_limit=256M\npost_max_size=64M\nupload_max_filesize=64M\nlog_errors=On\nexpose_php=Off\n".to_string();
    if let Some(lib) = path.parent() {
        if let Ok(entries) = std::fs::read_dir(lib.join("php/extensions")) {
            if let Some(extension) = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path().join("opcache.so"))
                .find(|p| p.is_file())
            {
                text.push_str(&format!(
                    "zend_extension=\"{}\"\nopcache.enable=1\n",
                    extension.to_string_lossy().replace('\\', "/")
                ));
            }
        }
    }
    crate::state::private_file(path, text.as_bytes())
}

async fn github_source(
    s: &State,
    task: &str,
    repo: &str,
    prefix: &str,
    dest: &Path,
) -> Result<PathBuf> {
    let release: Value = s
        .http
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let asset = release["assets"]
        .as_array()
        .and_then(|a| {
            a.iter().find(|a| {
                a["name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".tar.gz"))
            })
        })
        .context("官方发行页缺少源码包")?;
    source(
        s,
        task,
        asset["browser_download_url"].as_str().unwrap(),
        None,
        dest,
    )
    .await
}

async fn build_dependencies(s: &State, task: &str) -> Result<Vec<(String, String)>> {
    let prefix = s.root.join("toolchain/deps");
    let work = s.root.join("cache/build-deps");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(prefix.join("lib/pkgconfig"))?;
    let paths = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let mut env = vec![
        (
            "PATH".into(),
            format!("{}:{paths}", prefix.join("bin").display()),
        ),
        (
            "PKG_CONFIG_PATH".into(),
            prefix.join("lib/pkgconfig").to_string_lossy().into(),
        ),
        (
            "CFLAGS".into(),
            format!("-O2 -I{}", prefix.join("include").display()),
        ),
        (
            "LDFLAGS".into(),
            format!("-L{}", prefix.join("lib").display()),
        ),
    ];
    let jobs = std::thread::available_parallelism()
        .map(|v| v.get().min(8))
        .unwrap_or(2)
        .to_string();
    if !prefix.join("bin/pkg-config").exists() {
        let src = source(
            s,
            task,
            "https://distfiles.ariadne.space/pkgconf/pkgconf-2.3.0.tar.xz",
            None,
            &work.join("pkgconf"),
        )
        .await?;
        run(
            s,
            task,
            &src.join("configure"),
            &[
                format!("--prefix={}", prefix.display()),
                "--disable-shared".into(),
            ],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &["-j".into(), jobs.clone()],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &args(&["install"]),
            Some(&src),
            &env,
        )
        .await?;
        if !prefix.join("bin/pkg-config").exists() {
            std::fs::copy(prefix.join("bin/pkgconf"), prefix.join("bin/pkg-config"))?;
        }
    }
    if !prefix.join("lib/libssl.a").exists() {
        let url = "https://www.openssl.org/source/openssl-3.5.4.tar.gz";
        let sum = s
            .http
            .get(format!("{url}.sha256"))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let src = source(
            s,
            task,
            url,
            Some(sum.split_whitespace().next().context("OpenSSL 摘要为空")?),
            &work.join("openssl"),
        )
        .await?;
        run(
            s,
            task,
            &src.join("config"),
            &[
                format!("--prefix={}", prefix.display()),
                format!("--openssldir={}", prefix.join("ssl").display()),
                "no-shared".into(),
                "no-tests".into(),
                "--libdir=lib".into(),
            ],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &["-j".into(), jobs.clone()],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &args(&["install_sw"]),
            Some(&src),
            &env,
        )
        .await?;
    }
    if !prefix.join("lib/libxml2.a").exists() {
        let src = source(
            s,
            task,
            "https://download.gnome.org/sources/libxml2/2.13/libxml2-2.13.9.tar.xz",
            None,
            &work.join("libxml"),
        )
        .await?;
        run(
            s,
            task,
            &src.join("configure"),
            &[
                format!("--prefix={}", prefix.display()),
                "--disable-shared".into(),
                "--without-python".into(),
                "--without-lzma".into(),
                "--without-zlib".into(),
                "--without-iconv".into(),
            ],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &["-j".into(), jobs],
            Some(&src),
            &env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &args(&["install"]),
            Some(&src),
            &env,
        )
        .await?;
    }
    if cfg!(target_os = "macos") {
        let out = Command::new("xcrun")
            .args(["--show-sdk-path"])
            .output()
            .await?;
        let sdk = String::from_utf8(out.stdout)?.trim().to_string();
        anyhow::ensure!(!sdk.is_empty(), "需要 Xcode Command Line Tools");
        for (name, lib, version) in [
            ("libcurl", "curl", "8.7.1"),
            ("sqlite3", "sqlite3", "3.40.0"),
            ("zlib", "z", "1.2.12"),
        ] {
            let pc=format!("prefix={sdk}/usr\nlibdir=${{prefix}}/lib\nincludedir=${{prefix}}/include\nName: {name}\nDescription: macOS SDK {name}\nVersion: {version}\nLibs: -l{lib}\nCflags: -I${{includedir}}\n");
            std::fs::write(prefix.join("lib/pkgconfig").join(format!("{name}.pc")), pc)?;
        }
        env.push(("SDKROOT".into(), sdk));
    }
    Ok(env)
}

async fn cmake_tool(s: &State, task: &str) -> Result<PathBuf> {
    if Command::new("cmake")
        .arg("--version")
        .output()
        .await
        .is_ok_and(|o| o.status.success())
    {
        return Ok("cmake".into());
    }
    let base = s.root.join("toolchain/cmake");
    let relative = if cfg!(target_os = "macos") {
        "CMake.app/Contents/bin/cmake"
    } else {
        "bin/cmake"
    };
    let binary = base.join(relative);
    if binary.is_file() {
        return Ok(binary);
    }
    let release: Value = s
        .http
        .get("https://api.github.com/repos/Kitware/CMake/releases/latest")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let suffix = if cfg!(target_os = "macos") {
        "macos-universal.tar.gz"
    } else if cfg!(target_arch = "aarch64") {
        "linux-aarch64.tar.gz"
    } else {
        "linux-x86_64.tar.gz"
    };
    let assets = release["assets"].as_array().context("CMake 发行附件缺失")?;
    let asset = assets
        .iter()
        .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(suffix)))
        .context("没有当前平台的官方 CMake 包")?;
    let sums = assets
        .iter()
        .find(|a| {
            a["name"]
                .as_str()
                .is_some_and(|n| n.ends_with("SHA-256.txt"))
        })
        .context("CMake 摘要文件缺失")?;
    let text = s
        .http
        .get(sums["browser_download_url"].as_str().unwrap())
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let name = asset["name"].as_str().unwrap();
    let sha = text
        .lines()
        .find_map(|l| {
            let mut p = l.split_whitespace();
            let hash = p.next()?;
            let filename = p.next()?;
            if filename.trim_start_matches('*') == name {
                Some(hash)
            } else {
                None
            }
        })
        .context("CMake 摘要缺失")?;
    let work = s
        .root
        .join("cache")
        .join(format!("cmake-{}", uuid::Uuid::new_v4()));
    let extracted = source(
        s,
        task,
        asset["browser_download_url"].as_str().unwrap(),
        Some(sha),
        &work,
    )
    .await?;
    std::fs::rename(extracted, &base)?;
    anyhow::ensure!(binary.is_file(), "CMake 解压后缺少执行程序");
    Ok(binary)
}
async fn build_php_image_dependencies(
    s: &State,
    task: &str,
    env: &[(String, String)],
) -> Result<()> {
    let prefix = s.root.join("toolchain/deps");
    let work = s.root.join("cache/build-deps");
    let jobs = std::thread::available_parallelism()
        .map(|v| v.get().min(8))
        .unwrap_or(2)
        .to_string();
    for (name, marker, url, sha, extra) in [
        (
            "iconv",
            "lib/libiconv.a",
            "https://ftp.gnu.org/pub/gnu/libiconv/libiconv-1.18.tar.gz",
            None,
            vec![],
        ),
        (
            "png",
            "lib/libpng.a",
            "https://codeload.github.com/pnggroup/libpng/tar.gz/refs/tags/v1.6.59",
            Some("2540302a1844ad2b2b501977abecfa850f265f97b78f065a712ab4074a89f5b5"),
            vec![],
        ),
        (
            "jpeg",
            "lib/libjpeg.a",
            "https://www.ijg.org/files/jpegsrc.v10.tar.gz",
            None,
            vec![],
        ),
        (
            "freetype",
            "lib/libfreetype.a",
            "https://download.savannah.gnu.org/releases/freetype/freetype-2.14.1.tar.xz",
            None,
            vec![
                "--without-harfbuzz",
                "--without-brotli",
                "--without-bzip2",
                "--without-png",
            ],
        ),
    ] {
        if prefix.join(marker).is_file() {
            continue;
        }
        s.log(task, &format!("构建 PHP 图像依赖 {name}"));
        let src = source(s, task, url, sha, &work.join(name)).await?;
        let mut cfg = vec![
            format!("--prefix={}", prefix.display()),
            "--disable-shared".into(),
            "--enable-static".into(),
            "--with-pic".into(),
        ];
        cfg.extend(extra.into_iter().map(String::from));
        run(s, task, &src.join("configure"), &cfg, Some(&src), env).await?;
        run(
            s,
            task,
            Path::new("make"),
            &["-j".into(), jobs.clone()],
            Some(&src),
            env,
        )
        .await?;
        run(
            s,
            task,
            Path::new("make"),
            &args(&["install"]),
            Some(&src),
            env,
        )
        .await?;
    }
    if !prefix.join("lib/libzip.a").is_file() {
        let cmake = cmake_tool(s, task).await?;
        let src = source(
            s,
            task,
            "https://libzip.org/download/libzip-1.12.1.tar.xz",
            None,
            &work.join("libzip"),
        )
        .await?;
        let build = src.join("pqs-build");
        let mut cfg = vec![
            "-S".into(),
            src.to_string_lossy().into(),
            "-B".into(),
            build.to_string_lossy().into(),
            format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()),
            "-DCMAKE_INSTALL_LIBDIR=lib".into(),
            "-DCMAKE_POSITION_INDEPENDENT_CODE=ON".into(),
            "-DCMAKE_BUILD_TYPE=Release".into(),
        ];
        for option in [
            "BUILD_SHARED_LIBS",
            "ENABLE_COMMONCRYPTO",
            "ENABLE_GNUTLS",
            "ENABLE_MBEDTLS",
            "ENABLE_OPENSSL",
            "ENABLE_BZIP2",
            "ENABLE_LZMA",
            "ENABLE_ZSTD",
            "BUILD_TOOLS",
            "BUILD_REGRESS",
            "BUILD_EXAMPLES",
            "BUILD_DOC",
        ] {
            cfg.push(format!("-D{option}=OFF"));
        }
        run(s, task, &cmake, &cfg, Some(&src), env).await?;
        run(
            s,
            task,
            &cmake,
            &[
                "--build".into(),
                build.to_string_lossy().into(),
                "--parallel".into(),
                jobs,
            ],
            Some(&src),
            env,
        )
        .await?;
        run(
            s,
            task,
            &cmake,
            &["--install".into(), build.to_string_lossy().into()],
            Some(&src),
            env,
        )
        .await?;
    }
    Ok(())
}

async fn install_node(
    s: &State,
    task: &str,
    branch: &str,
    prefix: &Path,
    scratch: &Path,
) -> Result<(String, PathBuf, String)> {
    let releases: Value = s
        .http
        .get("https://nodejs.org/dist/index.json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let release = releases
        .as_array()
        .context("Node.js 版本索引无效")?
        .iter()
        .find(|r| {
            r["version"]
                .as_str()
                .is_some_and(|v| matches(v.trim_start_matches('v'), branch))
        })
        .context("官方未提供所选 Node.js 版本")?;
    let version = release["version"].as_str().unwrap();
    let os = if cfg!(windows) {
        "win"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let name = format!(
        "node-{version}-{os}-{arch}.{}",
        if cfg!(windows) { "zip" } else { "tar.xz" }
    );
    let origin = format!("https://nodejs.org/dist/{version}/{name}");
    let sums = s
        .http
        .get(format!("https://nodejs.org/dist/{version}/SHASUMS256.txt"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let hash = sums
        .lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let sha = it.next()?;
            if it.next()? == name {
                Some(sha)
            } else {
                None
            }
        })
        .context("Node.js 包缺少官方 SHA256")?;
    let archive = scratch.join(&name);
    download(s, task, &origin, &archive, Some(hash)).await?;
    let extracted = if cfg!(windows) {
        unzip(&archive, &scratch.join("node"))?
    } else {
        unpack(&archive, &scratch.join("node"))?
    };
    anyhow::ensure!(!prefix.exists(), "Node.js 安装目录已存在，请检查失败目录");
    std::fs::rename(extracted, prefix)?;
    let bin = prefix.join(if cfg!(windows) {
        "node.exe"
    } else {
        "bin/node"
    });
    Ok((version.trim_start_matches('v').into(), bin, origin))
}

async fn install_mysql(
    s: &State,
    task: &str,
    branch: &str,
    prefix: &Path,
    scratch: &Path,
) -> Result<(String, PathBuf, String)> {
    let formula = s
        .http
        .get(format!(
            "https://formulae.brew.sh/api/formula/{}.json",
            if branch == "26.10" {
                "mysql".to_string()
            } else {
                format!("mysql@{branch}")
            }
        ))
        .send()
        .await?;
    let version = if formula.status().is_success() {
        let j: Value = formula.json().await?;
        j["versions"]["stable"]
            .as_str()
            .context("无法读取 MySQL 正式版本")?
            .to_string()
    } else if branch == "5.7" {
        "5.7.44".into()
    } else {
        anyhow::bail!("官方版本元数据暂不可用，请添加已解压官方 mysqld 环境")
    };
    let platforms: Vec<&str> = if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            vec!["macos15-arm64", "macos14-arm64", "macos13-arm64"]
        } else {
            vec![
                "macos15-x86_64",
                "macos14-x86_64",
                "macos13-x86_64",
                "macos10.14-x86_64",
            ]
        }
    } else {
        vec![
            "linux-glibc2.28-x86_64-minimal",
            "linux-glibc2.17-x86_64-minimal",
            "linux-glibc2.12-x86_64",
        ]
    };
    let mut chosen = None;
    'outer: for platform in platforms {
        for extension in ["tar.gz", "tar.xz"] {
            let file = format!("mysql-{version}-{platform}.{extension}");
            for directory in [
                format!("https://cdn.mysql.com/Downloads/MySQL-{branch}"),
                format!("https://cdn.mysql.com/archives/mysql-{branch}"),
            ] {
                let url = format!("{directory}/{file}");
                if s.http
                    .head(&url)
                    .timeout(std::time::Duration::from_secs(12))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                {
                    chosen = Some(url);
                    break 'outer;
                }
            }
        }
    }
    let url=chosen.context("官方没有找到匹配当前系统与架构的 MySQL 包；旧版 Apple Silicon 兼容尚未验证，请添加兼容官方环境或使用外部数据库")?;
    let src = source(s, task, &url, None, &scratch.join("mysql")).await?;
    anyhow::ensure!(!prefix.exists(), "目标目录已存在，请先清理失败安装目录");
    std::fs::rename(&src, prefix)?;
    let bin = prefix.join("bin/mysqld");
    anyhow::ensure!(bin.exists(), "官方包中没有 mysqld");
    Ok((version, bin, url))
}

pub async fn register(s: &State, component: &str, bin: &str) -> Result<Runtime> {
    anyhow::ensure!(
        ["php", "nginx", "mysql", "redis", "composer", "node"].contains(&component),
        "不支持的组件"
    );
    let path = Path::new(bin).canonicalize()?;
    anyhow::ensure!(path.is_file(), "请选择可执行文件");
    if let Some(existing) = s.list::<Runtime>("runtime")?.into_iter().find(|r| {
        r.component == component && Path::new(&r.bin).canonicalize().ok().as_ref() == Some(&path)
    }) {
        return Ok(existing);
    }

    anyhow::ensure!(
        component != "node" || node_npm_cli(&path).is_some(),
        "所选 Node.js 缺少 npm，请选择完整 Node.js 环境或由软件自动安装"
    );
    let arg = if component == "nginx" {
        "-v"
    } else {
        "--version"
    };
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        Command::new(&path).arg(arg).kill_on_drop(true).output(),
    )
    .await??;
    let txt = format!(
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let version = parse_version(&txt).context("无法识别版本，请检查组件可执行文件")?;
    let r = Runtime {
        id: uuid::Uuid::new_v4().to_string(),
        component: component.into(),
        version,
        bin: path.to_string_lossy().into(),
        source: "用户指定".into(),
        managed: false,
    };
    s.put("runtime", &r.id, &r)?;
    Ok(r)
}

fn unzip(archive: &Path, target: &Path) -> Result<PathBuf> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    let mut size = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let path = entry.enclosed_name().context("ZIP 路径越界")?;
        anyhow::ensure!(!entry.is_symlink(), "ZIP 中不允许符号链接");
        size += entry.size();
        anyhow::ensure!(size < 8 * 1024 * 1024 * 1024, "ZIP 解压大小超限");
        let dest = target.join(path);
        if entry.is_dir() {
            std::fs::create_dir_all(dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = std::fs::File::create(dest)?;
            std::io::copy(&mut entry, &mut file)?;
        }
    }
    let dirs = std::fs::read_dir(target)?
        .filter_map(|e| e.ok())
        .collect::<Vec<_>>();
    if dirs.len() == 1 && dirs[0].path().is_dir() {
        Ok(dirs[0].path())
    } else {
        Ok(target.to_path_buf())
    }
}
/// 解析 Redis 官方源码的 Windows 兼容构建清单，按所选系列取最高补丁版本。
///
/// Windows 没有 Redis 官方发行包，只能使用第三方基于官方源码编译的 MSYS2 构建。
/// 这里只接受解压即用的 `-Windows-x64-msys2.zip`，忽略草稿版本、cygwin 变体与带服务安装的变体。
fn windows_redis_release(releases: &Value, branch: &str) -> Result<(String, String, Option<String>)> {
    let prefix = format!("{branch}.");
    let mut best: Option<(String, String, Option<String>)> = None;
    for release in releases.as_array().into_iter().flatten() {
        if release["draft"].as_bool() == Some(true) {
            continue;
        }
        let Some(tag) = release["tag_name"].as_str() else {
            continue;
        };
        if !tag.starts_with(&prefix) {
            continue;
        }
        let Some(version) = parse_version(tag) else {
            continue;
        };
        let Some(asset) = release["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|asset| {
                asset["name"]
                    .as_str()
                    .is_some_and(|name| name.ends_with("-Windows-x64-msys2.zip"))
            })
        else {
            continue;
        };
        let Some(url) = asset["browser_download_url"].as_str() else {
            continue;
        };
        let sha = asset["digest"]
            .as_str()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .map(|digest| digest.to_string());
        let higher = best
            .as_ref()
            .is_none_or(|(current, _, _)| version_tuple(&version) > version_tuple(current));
        if higher {
            best = Some((version, url.to_string(), sha));
        }
    }
    best.ok_or_else(|| {
        anyhow::anyhow!(
            "Windows 上没有 Redis {branch} 系列的官方源码兼容构建；请在运行环境中登记外部 Redis 服务器后重试"
        )
    })
}

async fn windows_redis_releases(s: &State) -> Result<Value> {
    let mut all = Vec::new();
    for page in 1..=2u32 {
        let response = s
            .http
            .get(format!(
                "https://api.github.com/repos/redis-windows/redis-windows/releases?per_page=100&page={page}"
            ))
            .send()
            .await
            .context("无法访问 Redis Windows 兼容构建发布页，请检查网络后重试，或在运行环境中登记外部 Redis")?;
        anyhow::ensure!(
            response.status().is_success(),
            "Redis Windows 兼容构建发布接口返回 HTTP {}，请稍后重试或在运行环境中登记外部 Redis",
            response.status()
        );
        let list: Value = response
            .json()
            .await
            .context("Redis Windows 兼容构建发布信息格式异常")?;
        let items = list
            .as_array()
            .context("Redis Windows 兼容构建发布信息格式异常")?;
        all.extend(items.iter().cloned());
        if items.len() < 100 {
            break;
        }
    }
    Ok(Value::Array(all))
}

async fn install_windows(
    s: &State,
    task: &str,
    component: &str,
    branch: &str,
    prefix: &Path,
    scratch: &Path,
) -> Result<Runtime> {
    let (version,url,sha,binary)=match component{
        "php"=>{
            let json:Value=s.http.get("https://downloads.php.net/~windows/releases/releases.json").send().await?.error_for_status()?.json().await?;
            let release=&json[branch];
            if let Some(build)=release.as_object().and_then(|m|m.iter().find(|(k,_)|k.starts_with("nts-")&&k.ends_with("-x64")).map(|(_,v)|v)){
                (release["version"].as_str().context("PHP 官方版本缺失")?.to_string(),format!("https://downloads.php.net/~windows/releases/{}",build["zip"]["path"].as_str().context("PHP Windows 包缺失")?),build["zip"]["sha256"].as_str().map(String::from),"php.exe")
            }else{
                let page=s.http.get("https://downloads.php.net/~windows/releases/archives/").send().await?.error_for_status()?.text().await?;let mut files=page.split('"').filter(|f|f.starts_with(&format!("php-{branch}."))&&f.contains("-nts-")&&f.ends_with("-x64.zip")).map(String::from).collect::<Vec<_>>();files.sort_by_key(|f|std::cmp::Reverse(version_tuple(f.trim_start_matches("php-"))));let file=files.first().context("官方未提供该分支的 Windows x64 NTS 包")?;let version=parse_version(file).context("PHP 版本无效")?;
                (version,format!("https://downloads.php.net/~windows/releases/archives/{file}"),None,"php.exe")
            }
        },
        "nginx"=>{
            let page=s.http.get("https://nginx.org/en/download.html").send().await?.error_for_status()?.text().await?;let mut versions=page.split("nginx-").filter_map(|p|p.split_once(".zip").map(|(v,_)|v)).filter(|v|v.bytes().all(|b|b.is_ascii_digit()||b==b'.')&&matches(v,branch)).map(String::from).collect::<Vec<_>>();versions.sort_by_key(|v|std::cmp::Reverse(version_tuple(v)));let version=versions.first().context("官方未找到 Nginx Windows 版本")?.clone();(version.clone(),format!("https://nginx.org/download/nginx-{version}.zip"),None,"nginx.exe")
        },
        "mysql"=>{
            let j:Value=s.http.get(format!("https://formulae.brew.sh/api/formula/{}.json",if branch=="26.10"{"mysql".to_string()}else{format!("mysql@{branch}")})).send().await?.error_for_status()?.json().await?;let v=j["versions"]["stable"].as_str().context("MySQL 版本元数据缺失")?.to_string();(v.clone(),format!("https://cdn.mysql.com/Downloads/MySQL-{branch}/mysql-{v}-winx64.zip"),None,"bin/mysqld.exe")
        },
        "redis"=>{
            s.log(task,"Windows 没有 Redis 官方发行包，改为安装 Redis 官方源码的 Windows 兼容构建");
            let releases=windows_redis_releases(s).await?;
            let (version,url,sha)=windows_redis_release(&releases,branch)?;
            (version,url,sha,"redis-server.exe")
        },
        _=>anyhow::bail!("组件无 Windows 安装方案")
    };
    let archive = scratch.join("download.zip");
    download(s, task, &url, &archive, sha.as_deref()).await?;
    let extracted = unzip(&archive, &scratch.join("extracted"))?;
    if prefix.exists() {
        anyhow::ensure!(
            !prefix.join(binary).exists(),
            "完整环境目录已存在，请先停止使用该环境的项目并检查安装目录"
        );
        std::fs::remove_dir_all(prefix)?;
    }
    std::fs::rename(extracted, prefix)?;
    let bin = prefix.join(binary);
    anyhow::ensure!(bin.is_file(), "安装包缺少可执行文件");
    if component == "php" {
        let ini = format!(
            "extension_dir=\"{}\"\ndate.timezone=Asia/Shanghai\nexpose_php=Off\n",
            prefix.join("ext").to_string_lossy().replace('\\', "/")
        );
        let mut ini = ini;
        for ext in [
            "curl",
            "mbstring",
            "mysqli",
            "pdo_mysql",
            "openssl",
            "fileinfo",
            "intl",
            "gd",
            "gd2",
            "zip",
        ] {
            if prefix.join("ext").join(format!("php_{ext}.dll")).exists() {
                ini.push_str(&format!("extension=php_{ext}.dll\n"));
            }
        }
        crate::state::private_file(&prefix.join("php.ini"), ini.as_bytes())?;
    }
    let r = Runtime {
        id: format!("{component}-{version}"),
        component: component.into(),
        version,
        bin: bin.to_string_lossy().into(),
        source: if component == "redis" {
            format!("官方源码的 Windows 兼容构建（第三方）· {url}")
        } else {
            format!("官方 Windows 发行包 · {url}")
        },
        managed: true,
    };
    let arg = if component == "nginx" {
        "-v"
    } else {
        "--version"
    };
    let hint = if component == "redis" {
        "Redis Windows 兼容构建无法运行，请确认系统为 x64，或在运行环境中登记外部 Redis"
    } else {
        "组件不能运行，请安装相应的微软 VC++ 运行库"
    };
    let output = Command::new(&r.bin)
        .arg(arg)
        .output()
        .await
        .context(hint)?;
    anyhow::ensure!(output.status.success(), "{hint}");
    s.put("runtime", &r.id, &r)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "network download diagnostic"]
    async fn probe_png_download() {
        let tmp = tempfile::tempdir().unwrap();
        let s = crate::state::Inner::open(tmp.path().into(), false).unwrap();
        let t = s.task("PNG 下载检查", "test").unwrap();
        let url = "https://codeload.github.com/pnggroup/libpng/tar.gz/refs/tags/v1.6.59";
        let response = s.http.get(url).send().await.unwrap();
        println!(
            "status={} type={:?}",
            response.status(),
            response.headers().get("content-type")
        );
        let bytes = response.bytes().await.unwrap();
        println!(
            "length={} magic={:?} hash={}",
            bytes.len(),
            &bytes[..bytes.len().min(12)],
            hex::encode(Sha256::digest(&bytes))
        );
        download(
            &s,
            &t.id,
            url,
            &tmp.path().join("png.tar.xz"),
            Some("2540302a1844ad2b2b501977abecfa850f265f97b78f065a712ab4074a89f5b5"),
        )
        .await
        .unwrap();
    }
    #[test]
    fn node_requires_complete_npm_environment() {
        let dir = tempfile::tempdir().unwrap();
        let node = dir.path().join(if cfg!(windows) {
            "node.exe"
        } else {
            "bin/node"
        });
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, b"node").unwrap();
        assert!(node_npm_cli(&node).is_none());
        let npm = dir.path().join(if cfg!(windows) {
            "node_modules/npm/bin/npm-cli.js"
        } else {
            "lib/node_modules/npm/bin/npm-cli.js"
        });
        std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
        std::fs::write(&npm, b"npm").unwrap();
        assert_eq!(node_npm_cli(&node).unwrap(), npm.canonicalize().unwrap());
    }
    #[test]
    fn versions() {
        assert_eq!(parse_version("PHP 8.4.16 (cli)"), Some("8.4.16".into()));
        assert!(matches("5.6.40", "5.6"));
        assert!(!matches("8.4.1", "8.0"));
    }
    fn redis_release_fixture() -> Value {
        json!([
            {"tag_name":"8.12.1","draft":false,"assets":[
                {"name":"Redis-8.12.1-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/8.12.1-msys2.zip","digest":"sha256:aaa"},
                {"name":"Redis-8.12.1-Windows-x64-cygwin.zip","browser_download_url":"https://example.invalid/8.12.1-cygwin.zip","digest":"sha256:bbb"}
            ]},
            {"tag_name":"7.4.11","draft":false,"assets":[
                {"name":"Redis-7.4.11-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/7.4.11.zip","digest":"sha256:eee"}
            ]},
            {"tag_name":"7.4.10","draft":true,"assets":[
                {"name":"Redis-7.4.10-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/7.4.10.zip","digest":"sha256:fff"}
            ]},
            {"tag_name":"7.4.9","draft":false,"assets":[
                {"name":"Redis-7.4.9-Windows-x64-msys2-with-Service.zip","browser_download_url":"https://example.invalid/7.4.9-service.zip","digest":"sha256:ccc"},
                {"name":"Redis-7.4.9-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/7.4.9.zip","digest":"sha256:ddd"}
            ]},
            {"tag_name":"7.2.16","draft":false,"assets":[
                {"name":"Redis-7.2.16-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/7.2.16.zip","digest":"sha256:ggg"}
            ]}
        ])
    }
    #[test]
    fn windows_redis_picks_highest_patch_of_series() {
        let releases = redis_release_fixture();
        let (version, url, sha) = windows_redis_release(&releases, "7.4").unwrap();
        assert_eq!(version, "7.4.11");
        assert_eq!(url, "https://example.invalid/7.4.11.zip");
        assert_eq!(sha.as_deref(), Some("eee"));
        let (version, _, _) = windows_redis_release(&releases, "7.2").unwrap();
        assert_eq!(version, "7.2.16");
        let (version, _, _) = windows_redis_release(&releases, "8.12").unwrap();
        assert_eq!(version, "8.12.1");
    }
    #[test]
    fn windows_redis_skips_draft_and_other_variants() {
        let releases = redis_release_fixture();
        let (version, url, _) = windows_redis_release(&releases, "7.4").unwrap();
        assert_ne!(version, "7.4.10", "草稿版本不能安装");
        assert_ne!(version, "7.4.9", "存在更高补丁时必须选择更高版本");
        assert!(!url.contains("with-Service"), "带服务安装的变体不是解压即用包");
        assert!(!url.contains("cygwin"), "cygwin 变体不作为默认分发");
    }
    #[test]
    fn windows_redis_reports_missing_series() {
        let releases = redis_release_fixture();
        let error = windows_redis_release(&releases, "5.0").unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("5.0"), "错误信息应包含所请求的版本系列：{text}");
        assert!(text.contains("外部 Redis"), "错误信息应给出可行的替代方案：{text}");
    }
    #[test]
    fn windows_redis_without_digest_stays_installable() {
        let releases = json!([
            {"tag_name":"7.4.2","draft":false,"assets":[
                {"name":"Redis-7.4.2-Windows-x64-msys2.zip","browser_download_url":"https://example.invalid/7.4.2.zip"}
            ]}
        ]);
        let (version, url, sha) = windows_redis_release(&releases, "7.4").unwrap();
        assert_eq!(version, "7.4.2");
        assert_eq!(url, "https://example.invalid/7.4.2.zip");
        assert!(sha.is_none(), "缺少摘要时应返回空摘要，由下载阶段记录未校验");
    }
    #[test]
    fn hostile_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(tmp.path().join("bad.tar.gz")).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        h.set_mode(0o777);
        h.set_link_name("/etc/passwd").unwrap();
        h.set_cksum();
        builder
            .append_data(&mut h, "escape", std::io::empty())
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        assert!(unpack(&tmp.path().join("bad.tar.gz"), &tmp.path().join("out")).is_err());
    }
    #[test]
    fn zip_traversal_rejected() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("bad.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("../escape", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"unsafe").unwrap();
        zip.finish().unwrap();
        assert!(unzip(&path, &tmp.path().join("out")).is_err());
        assert!(!tmp.path().join("escape").exists());
    }
}
