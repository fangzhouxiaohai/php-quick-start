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
    json!({"php":["8.6","8.5","8.4","8.3","8.2","8.1","8.0","7.4","7.3","7.2","7.1","7.0","5.6"],"nginx":["stable","mainline","1.28","1.26","1.24"],"mysql":["26.10","9.7","8.4","8.0","5.7"],"redis":["8.12","8.2","8.0","7.4","7.2","7.0","6.2","6.0","5.0"],"composer":["latest","2.2"],"platform":std::env::consts::OS,"arch":std::env::consts::ARCH})
}
pub async fn discover(s: &State) -> Result<Vec<Runtime>> {
    let mut existing = s.list::<Runtime>("runtime")?;
    // Externally detected programs remain external; installing does not replace them.
    for component in ["php", "nginx", "mysql", "redis"] {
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
            if !bin.is_file() || existing.iter().any(|r| r.bin == bin.to_string_lossy()) {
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
        .filter(|r| Path::new(&r.bin).is_file())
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
    s.list::<Runtime>("runtime")?
        .into_iter()
        .find(|r| {
            r.component == component && matches(&r.version, version) && Path::new(&r.bin).is_file()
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
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    size += chunk.len() as u64;
                    anyhow::ensure!(size < 4 * 1024 * 1024 * 1024u64, "下载超出 4 GB 限制");
                    file.write_all(&chunk).await?;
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
        anyhow::ensure!(
            actual.eq_ignore_ascii_case(expected.trim()),
            "下载摘要校验失败"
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
pub async fn install(s: &State, task: &str, component: &str, branch: &str) -> Result<Runtime> {
    let _guard = s.installation.lock().await;
    if let Ok(r) = find(s, component, branch) {
        return Ok(r);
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
    let prefix = s
        .root
        .join("runtimes")
        .join(format!("{component}-{branch}"));
    let jobs = std::thread::available_parallelism()
        .map(|x| x.get().min(8))
        .unwrap_or(2)
        .to_string();
    let result: Result<Runtime> = async {
        if cfg!(windows) && component != "composer" {
            return install_windows(s, task, component, branch, &prefix, &scratch).await;
        }
        let (version, bin, origin) = match component {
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
                    "--without-iconv",
                ]);
                configure.push(format!("--prefix={}", prefix.display()));
                let env = if version_tuple(branch) >= (7, 4, 0) {
                    let env = build_dependencies(s, task).await?;
                    configure.extend(args(&[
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
    crate::state::private_file(path,b"[PHP]\ndate.timezone=Asia/Shanghai\nmemory_limit=256M\npost_max_size=64M\nupload_max_filesize=64M\nexpose_php=Off\n")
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
        ["php", "nginx", "mysql", "redis", "composer"].contains(&component),
        "不支持的组件"
    );
    let path = Path::new(bin).canonicalize()?;
    anyhow::ensure!(path.is_file(), "请选择可执行文件");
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
        "redis"=>anyhow::bail!("Windows 上的精确官方 Redis 版本需要 WSL / 容器；当前版本请连接外部 Redis，不能把非官方 redis-server.exe 当作官方版本"),
        _=>anyhow::bail!("组件无 Windows 安装方案")
    };
    let archive = scratch.join("download.zip");
    download(s, task, &url, &archive, sha.as_deref()).await?;
    let extracted = unzip(&archive, &scratch.join("extracted"))?;
    anyhow::ensure!(!prefix.exists(), "安装目标已存在，请先处理失败目录");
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
        source: format!("官方 Windows 发行包 · {url}"),
        managed: true,
    };
    let arg = if component == "nginx" {
        "-v"
    } else {
        "--version"
    };
    let output = Command::new(&r.bin)
        .arg(arg)
        .output()
        .await
        .context("组件无法运行，请检查微软 VC++ 运行库")?;
    anyhow::ensure!(
        output.status.success(),
        "组件不能运行，请安装相应的微软 VC++ 运行库"
    );
    s.put("runtime", &r.id, &r)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert_eq!(parse_version("PHP 8.4.16 (cli)"), Some("8.4.16".into()));
        assert!(matches("5.6.40", "5.6"));
        assert!(!matches("8.4.1", "8.0"));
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
