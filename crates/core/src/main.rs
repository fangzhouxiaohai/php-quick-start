use anyhow::{Context, Result};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|a| a == "--help") {
        println!("PHP Quick Start server\n  --bind 127.0.0.1:7390\n  --data-dir PATH\n  --static-dir dist\n  --init-admin (password from stdin)\n  --behind-tls-proxy (required with non-loopback bind)\nEnvironment: PQS_DATA_DIR, PQS_PROJECT_ROOT");
        return Ok(());
    }
    let arg = |key: &str| {
        args.iter()
            .position(|a| a == key)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let root = arg("--data-dir")
        .map(PathBuf::from)
        .unwrap_or_else(pqs_core::state::default_root);
    let s = pqs_core::state::Inner::open(root, true)?;
    if args.iter().any(|a| a == "--init-admin") {
        use std::io::Read;
        let mut password = String::new();
        std::io::stdin().read_to_string(&mut password)?;
        pqs_core::api::initialize_admin(&s, password.trim_end())?;
        println!("管理员已初始化");
        return Ok(());
    }
    let bind = arg("--bind").unwrap_or_else(|| "127.0.0.1:7390".into());
    let address: std::net::SocketAddr = bind.parse()?;
    let tls = args.iter().any(|a| a == "--behind-tls-proxy");
    anyhow::ensure!(
        address.ip().is_loopback() || tls,
        "远程监听必须使用 TLS 反向代理，并显式设置 --behind-tls-proxy"
    );
    if tls {
        s.set_meta("secure_cookie", "true")?;
    }
    anyhow::ensure!(
        s.meta("admin_hash").is_some(),
        "请先运行 --init-admin 从标准输入设置至少 12 位密码"
    );
    let assets = arg("--static-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("dist"));
    anyhow::ensure!(
        assets.join("index.html").is_file(),
        "网页资源不存在，请先 npm run build 并指定 --static-dir"
    );
    pqs_core::jobs::start_scheduler(s.clone());
    pqs_core::projects::restore(s.clone());
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .context("无法监听管理端口")?;
    println!("PHP Quick Start 管理服务已启动：{}", listener.local_addr()?);
    axum::serve(listener, pqs_core::api::router(s.clone(), assets))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    pqs_core::projects::stop_all(&s).await;
    Ok(())
}
