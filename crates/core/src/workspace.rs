use crate::{
    detect::{read_small, satisfies},
    models::Project,
    runtime,
    state::State,
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

fn directories(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut children = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some("vendor" | "node_modules" | ".git" | "runtime" | "dist" | "storage")
                )
            })
            .map(|e| e.path())
            .collect::<Vec<_>>();
        children.sort();
        dirs.extend(children.into_iter().take(80));
    }
    dirs
}
pub fn backend_root(input: &Path) -> Result<PathBuf> {
    let root = input.canonicalize()?;
    if root.join("composer.json").is_file()
        || root.join("index.php").is_file()
        || root.join("think").is_file()
    {
        return Ok(root);
    }
    let mut candidates = directories(&root)
        .into_iter()
        .skip(1)
        .filter(|p| p.join("composer.json").is_file() || p.join("think").is_file())
        .collect::<Vec<_>>();
    candidates.sort_by_key(
        |p| match p.file_name().and_then(|n| n.to_str()).unwrap_or("") {
            "backend" => 0,
            "api" => 1,
            "server" => 2,
            _ => 3,
        },
    );
    Ok(candidates.into_iter().next().unwrap_or(root))
}
pub fn inspect(root: &Path, backend: &Path) -> Value {
    let frontends=directories(root).into_iter().filter(|p|p!=backend).filter_map(|p|{
  let manifest:Value=serde_json::from_str(&read_small(&p.join("package.json"))?).ok()?;
  let scripts=manifest["scripts"].as_object()?;
  let script=if scripts.contains_key("dev"){"dev"}else if scripts.contains_key("serve"){"serve"}else if scripts.contains_key("start"){"start"}else{return None};
  let command=scripts[script].as_str().unwrap_or("");
  let vite=manifest["devDependencies"]["vite"].is_string()||manifest["dependencies"]["vite"].is_string()||command.contains("vite");
  let manager=manifest["packageManager"].as_str().map(String::from).unwrap_or_else(||if p.join("pnpm-lock.yaml").is_file(){"pnpm@10".into()}else if p.join("yarn.lock").is_file(){"yarn@1.22.22".into()}else{"npm".into()});
  let constraint=manifest["engines"]["node"].as_str().unwrap_or(">=20");
  let node=["24","22","20"].iter().find(|major|satisfies(&format!("{major}.99.99"),constraint)).unwrap_or(&"24");
  let env=read_small(&p.join(".env.development")).or_else(||read_small(&p.join(".env"))).unwrap_or_default();
  let proxy=env.lines().filter_map(|l|l.split_once('=')).find_map(|(k,v)|if ["VITE_APP_BASE_API","VITE_BASE_API","VITE_API_BASE_URL"].contains(&k.trim()){let v=v.trim().trim_matches(['\'', '"']);if v.starts_with('/')&&!v.starts_with("//"){Some(v.to_string())}else{None}}else{None}).unwrap_or("/api".into());
  Some(json!({"name":manifest["name"].as_str().unwrap_or(p.file_name().unwrap().to_str().unwrap_or("前端")),"path":p,"script":script,"framework":if vite{"Vite"}else{"自定义启动脚本"},"supported":vite,"package_manager":manager,"node":node,"node_constraint":constraint,"proxy_path":proxy}))
 }).collect::<Vec<_>>();
    json!({"root":root,"backend":backend,"frontends":frontends})
}
pub fn attach(p: &mut Project, input: &Path) -> Result<()> {
    let backend = Path::new(&p.path);
    let selected = input.canonicalize()?;
    let mut root = selected.clone();
    if selected == backend
        && backend
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| ["backend", "api", "server"].contains(&n))
    {
        if let Some(parent) = backend.parent() {
            let info = inspect(parent, backend);
            if info["frontends"].as_array().is_some_and(|a| !a.is_empty()) {
                root = parent.to_path_buf();
            }
        }
    }
    let info = inspect(&root, backend);
    p.workspace_root = root.to_string_lossy().into();
    if p.frontend_path.is_empty() {
        let chosen = info["frontends"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["supported"] == true)
            .min_by_key(|f| if f["name"] == "admin-ruoyi" { 0 } else { 1 });
        if let Some(front) = chosen {
            p.frontend_path = front["path"].as_str().unwrap().into();
            p.frontend_script = front["script"].as_str().unwrap().into();
            p.node = front["node"].as_str().unwrap().into();
            p.frontend_proxy = front["proxy_path"].as_str().unwrap().into();
        }
    }
    p.detected["workspace"] = info;
    Ok(())
}
pub fn validate(p: &Project) -> Result<()> {
    if p.frontend_path.is_empty() {
        return Ok(());
    }
    let root = Path::new(&p.workspace_root)
        .canonicalize()
        .context("项目工作区不存在")?;
    if let Ok(allowed) = std::env::var("PQS_PROJECT_ROOT") {
        anyhow::ensure!(
            root.starts_with(Path::new(&allowed).canonicalize()?),
            "前端工作区超出授权项目目录"
        );
    }
    let front = Path::new(&p.frontend_path)
        .canonicalize()
        .context("前端目录不存在")?;
    anyhow::ensure!(front.starts_with(&root), "前端目录必须位于项目工作区中");
    let info = inspect(&root, Path::new(&p.path));
    let candidate = info["frontends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"].as_str() == Some(p.frontend_path.as_str()))
        .context("前端目录没有可识别的启动脚本")?;
    anyhow::ensure!(
        candidate["supported"] == true,
        "当前前端自动代理适配支持 Vite 项目，其他启动器尚未适配"
    );
    anyhow::ensure!(
        candidate["node_constraint"]
            .as_str()
            .is_none_or(|c| satisfies(&format!("{}.99.99", p.node), c)),
        "Node.js 版本不符合前端要求"
    );
    anyhow::ensure!(
        p.frontend_proxy.starts_with('/')
            && !p.frontend_proxy.starts_with("//")
            && !p.frontend_proxy.contains(['\n', '\r', '\0']),
        "前端接口前缀无效"
    );
    anyhow::ensure!(
        p.frontend_port > 0 && p.frontend_port != p.port,
        "前后端端口不能相同"
    );
    Ok(())
}
pub fn dependencies_missing(p: &Project) -> bool {
    if p.frontend_path.is_empty() {
        return false;
    }
    let front = Path::new(&p.frontend_path);
    std::fs::read_to_string(front.join("node_modules/.pqs-installed"))
        .ok()
        .as_deref()
        != Some(dependency_fingerprint(front).as_str())
}
fn dependency_fingerprint(front: &Path) -> String {
    let mut digest = Sha256::new();
    for name in [
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ] {
        if let Ok(bytes) = std::fs::read(front.join(name)) {
            digest.update(name.as_bytes());
            digest.update(bytes);
        }
    }
    hex::encode(digest.finalize())
}
pub async fn start_frontend(
    s: &State,
    p: &Project,
    task: &str,
    instance: &Path,
) -> Result<Option<crate::state::OwnedProcess>> {
    if p.frontend_path.is_empty() {
        return Ok(None);
    }
    validate(p)?;
    anyhow::ensure!(
        std::net::TcpListener::bind(("127.0.0.1", p.frontend_port)).is_ok(),
        "前端端口 {} 已被占用",
        p.frontend_port
    );
    let node = runtime::find(s, "node", &p.node)?;
    s.set_meta(&format!("runtime:{}:node", p.id), &node.id)?;
    let bin = Path::new(&node.bin);
    let npm = runtime::node_npm_cli(bin).context("所选 Node.js 缺少 npm，请安装完整环境")?;
    let path = format!(
        "{}{}{}",
        bin.parent().unwrap().display(),
        if cfg!(windows) { ";" } else { ":" },
        std::env::var("PATH").unwrap_or_default()
    );
    let env = vec![
        ("PATH".into(), path),
        ("CI".into(), "true".into()),
        ("HUSKY".into(), "0".into()),
    ];
    let front = Path::new(&p.frontend_path);
    let info = inspect(Path::new(&p.workspace_root), Path::new(&p.path));
    let selected = info["frontends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == p.frontend_path)
        .unwrap();
    let manager = selected["package_manager"].as_str().unwrap();
    let fingerprint = dependency_fingerprint(front);
    if std::fs::read_to_string(front.join("node_modules/.pqs-installed"))
        .ok()
        .as_deref()
        != Some(fingerprint.as_str())
    {
        let (program, arguments) = if manager == "npm" {
            (
                npm.clone(),
                vec![
                    if front.join("package-lock.json").exists() {
                        "ci".into()
                    } else {
                        "install".into()
                    },
                    "--no-audit".into(),
                    "--no-fund".into(),
                ],
            )
        } else {
            let package_root = s
                .root
                .join("toolchain/package-managers")
                .join(manager.replace(['@', '/'], "-"));
            let package = manager.split('@').next().unwrap_or("pnpm");
            anyhow::ensure!(["pnpm", "yarn"].contains(&package), "包管理器尚不支持");
            let relative = if package == "pnpm" {
                "node_modules/pnpm/bin/pnpm.cjs"
            } else {
                "node_modules/yarn/bin/yarn.js"
            };
            if !package_root.join(relative).is_file() {
                runtime::run(
                    s,
                    task,
                    bin,
                    &[
                        npm.to_string_lossy().into(),
                        "install".into(),
                        "--prefix".into(),
                        package_root.to_string_lossy().into(),
                        manager.into(),
                        "--no-audit".into(),
                        "--no-fund".into(),
                    ],
                    Some(front),
                    &env,
                )
                .await?;
            }
            (
                package_root.join(relative),
                vec!["install".into(), "--frozen-lockfile".into()],
            )
        };
        let mut args = vec![program.to_string_lossy().into()];
        args.extend(arguments);
        runtime::run(s, task, bin, &args, Some(front), &env).await?;
        std::fs::create_dir_all(front.join("node_modules"))?;
        std::fs::write(
            front.join("node_modules/.pqs-installed"),
            dependency_fingerprint(front),
        )?;
    }
    let entry = front.join("node_modules/vite/dist/node/index.js");
    anyhow::ensure!(entry.is_file(), "前端依赖中没有 Vite，无法自动配置代理");
    let wrapper = format!(
        r#"import {{pathToFileURL}} from 'node:url';
const {{createServer,loadConfigFromFile,mergeConfig}}=await import(pathToFileURL({vite}));
const root={root};const loaded=await loadConfigFromFile({{command:'serve',mode:'development'}},undefined,root);
const base=loaded?.config||{{}};const target={target};
const proxy={{...base.server?.proxy}};
for(const [key,value] of Object.entries(proxy)){{if(typeof value==='object'&&/^https?:\/\/(localhost|127\.0\.0\.1)(:|\/|$)/.test(String(value.target||'')))proxy[key]={{...value,target}};}}
const prefix={proxy};proxy[prefix]={{target,changeOrigin:true,rewrite:path=>path.startsWith(prefix)?path.slice(prefix.length)||'/':path}};
const server=await createServer(mergeConfig(base,{{root,configFile:false,server:{{host:'127.0.0.1',port:{port},strictPort:true,open:false,proxy}}}}));
await server.listen();server.printUrls();
"#,
        vite = json!(entry.to_string_lossy()),
        root = json!(p.frontend_path),
        target = json!(format!("http://127.0.0.1:{}", p.port)),
        proxy = json!(p.frontend_proxy),
        port = p.frontend_port
    );
    let script = instance.join("frontend.mjs");
    std::fs::write(&script, wrapper)?;
    let process = crate::projects::child_with_env(
        &node.bin,
        &[script.to_string_lossy().into()],
        front,
        &instance.join("frontend.log"),
        &env,
    )
    .await?;
    crate::projects::wait_port(p.frontend_port).await?;
    s.log(
        task,
        &format!(
            "前端已启动：http://127.0.0.1:{}；接口转发到后端端口 {}",
            p.frontend_port, p.port
        ),
    );
    Ok(Some(process))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_separated_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let backend = tmp.path().join("backend");
        let frontend = tmp.path().join("admin");
        std::fs::create_dir_all(backend.join("public")).unwrap();
        std::fs::create_dir_all(&frontend).unwrap();
        std::fs::write(
            backend.join("composer.json"),
            r#"{"require":{"topthink/framework":"^8.0","php":">=8.2"}}"#,
        )
        .unwrap();
        std::fs::write(backend.join("public/index.php"), "<?php").unwrap();
        std::fs::write(frontend.join("package.json"),r#"{"scripts":{"dev":"vite"},"devDependencies":{"vite":"^7"},"engines":{"node":">=22"}}"#).unwrap();
        assert_eq!(
            backend_root(tmp.path()).unwrap(),
            backend.canonicalize().unwrap()
        );
        let mut p = crate::detect::scan(&backend).unwrap();
        attach(&mut p, tmp.path()).unwrap();
        assert_eq!(
            p.frontend_path,
            frontend.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(p.node, "24");
        assert_eq!(
            p.detected["workspace"]["frontends"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
