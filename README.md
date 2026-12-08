# PHP Quick Start

导入 PHP 项目，检测所需环境，确认后安装并启动。桌面客户端与服务器网页端共用 Rust 核心。

当前为 **0.2.4 可运行测试版**，不代表 [完整开发计划](DEVELOPMENT_PLAN.md) 已全部完成。实际交付范围、平台验证与剩余工作见 [开发状态](docs/IMPLEMENTATION_STATUS.md)。

## 安装包下载

Windows x64 安装程序与 macOS Universal 安装包发布在 [GitHub Releases](https://github.com/fangzhouxiaohai/php-quick-start/releases)。当前为预发布测试版，Windows 未签名，Mac 未进行 Developer ID 签名、公证。

## Mac 安装

安装包放在 [`artifacts/`](artifacts/)：打开 DMG，将 **PHP Quick Start** 拖入 Applications。Universal 安装包同时包含 Apple Silicon 和 Intel 可执行代码；本轮实际运行测试使用 Apple Silicon。

安装包采用本机 ad-hoc 签名，尚未使用 Apple Developer ID 签名、公证。通过网络下载后，macOS 可能要求在“系统设置 → 隐私与安全性”中明确允许打开。

运行环境按需下载，不包含在 DMG 中。当前 macOS 的 PHP / Nginx 使用官方源码构建，需要 Xcode Command Line Tools；MySQL 下载官方平台包。首次安装会比后续启动耗时，日志展示下载和编译过程。支持添加已有的完整 PHP、Nginx、MySQL 环境。

Windows 没有 Redis 官方发行包，软件安装 Redis 时使用官方源码的 Windows x64 兼容构建（第三方发布，MSYS2 编译），下载后按发布页提供的 SHA-256 校验，来源在运行环境列表中标注为“官方源码的 Windows 兼容构建（第三方）”。需要精确官方 Redis 的用户可登记已有的 WSL、容器或远程 Redis 实例。

关闭窗口后应用保留在托盘，项目与计划任务继续运行；从托盘菜单可重新打开或退出。退出应用会停止其管理的本地服务。电脑关机、休眠或应用退出期间不执行计划任务。

## 导入前后端项目

选择包含 `backend/` 和前端目录的共同根目录。程序会定位 PHP 后端，读取 Composer 约束、前端依赖与 Node.js 要求，默认选择一个已适配的前端；多个前端可在“项目设置 → 前端项目”切换。

确认方案后安装完整运行环境、准备 MySQL / Redis、生成连接配置并安装依赖。识别到的初始化 SQL 会列入方案，只有空库才执行。RuoYi-ThinkPHP 的已识别升级命令会在服务就绪后执行。前端使用独立生成的 Vite 启动 / 代理文件，原有 Vite 配置不改写。启动成功后自动使用默认浏览器打开最终入口：前后端项目打开前端，纯 PHP 项目打开站点。桌面端即使进度窗口已关闭或工作台已隐藏，也会在完成后打开；失败和取消不触发，历史记录不重复打开。停止项目会同时停止前后端及其托管服务。

旧版项目可先停止后点击“重新检测”。手动选定的 PHP 版本保留；不兼容时，可在启动方案点击“采用推荐版本”。本次 RuoYi 锁定依赖实际要求 PHP ≥8.4.1，不能只依据项目说明中的 ≥8.2。

当前前端自动启动覆盖 **Vite 开发服务**，适合本地开发；生产构建、静态资源部署、其他前端启动器和复杂工作区尚需完善。不要将开发服务器等同于正式生产部署。

## PHP 与运行环境管理

运行环境统一软件列表，在同一条目展示安装状态、服务实例、配置、扩展及卸载操作。PHP、Nginx、MySQL、Redis 提供独立实例启停、重启、日志和中文配置表单；PHP 目录含 79 项参数，PHP-FPM / Nginx / MySQL / Redis 分别含 10 / 28 / 27 / 22 项，支持搜索、用途说明、默认值、校验、备份与回滚。PHP 仅展示实际环境支持的指令；配置保存与服务应用分别处理。

扩展管理显示当前已启用项，并支持安装目录列出的常用扩展。缺扩展的旧 PHP 可安装独立完整环境，外部程序保留。全量 PECL 扩展管理尚未完成。

MySQL / Redis 实例行与配置窗口提供“密码”设置。MySQL 可选择项目账号或 root；Redis 在线设置后持久化，启停自动携带认证。关联的内置连接和项目环境变量同步更新。侧栏“关于我们”展示作者饮风一笑、邮箱及开源地址。

全部组件提供卸载 / 移除登记。卸载会展示目录、校验项目引用，只删除软件管理目录中的对应运行环境；网站、数据库和 Redis 数据保留。外部环境仅移除登记。

安装日志每 800 毫秒独立刷新并默认跟随最新行；向上翻看时暂停跟随，可回到底部或点击“回到最新日志”恢复。

## 当前功能

- 项目导入、框架 / 入口 / Composer 要求检测，项目类型和 PHP / MySQL / Redis 版本手动设置。
- 环境与项目依赖齐全时直接启动并打开网站；需要下载安装时才展示确认方案。
- 项目伪静态模板、规则编辑、校验预览、保存重载和回滚；ThinkPHP / PHP 8.5 弃用兼容开关。
- Nginx + PHP-FPM；Windows 对应官方 PHP NTS / php-cgi 安装路径。
- 项目级端口与独立实例，启停、启动健康检查、服务异常状态及真实日志。
- MySQL 初始化、项目数据库和账号创建、已有连接保留、数据库连接编辑。
- 内置 SQL 查询、表结构查看、数据分页、按主键新增 / 修改 / 删除、CSV 导出。
- 计划任务：PHP 脚本、框架命令、受控程序调用、数据库备份和证书检查；支持启停、立即执行和日志。
- Let's Encrypt / ZeroSSL ACME 接入，默认 SSL 申请意图、Nginx TLS 部署及续期任务代码。真实签发取决于域名、端口与 CA 验证条件；本轮未取得公网域名，不能标注已完成真实 CA 验收。
- 独立服务器 HTTP 服务、管理员登录、会话失效、来源校验、加密凭据与单实例锁。

版本目录涵盖 PHP 5.6+、MySQL 5.7+、Redis 5.0+ 等系列；**可见版本不等于每个操作系统 / 架构组合都已验证**。旧 PHP 在现代 macOS 上、MySQL 5.7 在 Apple Silicon 上仍需完成兼容验证；Windows 的 Redis 使用第三方兼容构建，不是 Redis 官方发行包，且目前只提供 x64。

## 本地开发

需要 Node.js 22+、Rust stable 和目标平台的 Tauri 构建依赖。

```sh
npm ci
npm run tauri dev
```

目录：

```text
src/                    Vue 桌面 / 网页界面
src-tauri/              Tauri 窗口、IPC、托盘与打包配置
crates/core/            项目检测、运行时、进程、数据库、任务、认证与 ACME
scripts/                测试与 Linux 安装脚本
tests/ui/               浏览器交互验收
artifacts/              交付的 Mac 安装包及摘要
design/                 效果图及设计来源
docs/                   测试记录、开发状态与维护说明
```

默认数据目录：macOS / Linux 为 `~/.local/share/php-quick-start`，Windows 为用户的 local application data 下 `php-quick-start`。可通过 `PQS_DATA_DIR` 指定独立目录。项目源代码保留在原目录，移除项目记录不删除源代码或数据库。

## 网页管理端

```sh
npm run build
cargo build -p pqs-core --release --bin pqs-server
./target/release/pqs-server --data-dir /path/to/pqs-data --init-admin
# 从标准输入读取至少 12 位密码，结束输入后继续；密码不放到命令参数中。
./target/release/pqs-server --data-dir /path/to/pqs-data --static-dir dist
```

浏览器访问 `http://127.0.0.1:7390`。服务器项目授权目录通过 `PQS_PROJECT_ROOT` 设置。远程管理默认使用 SSH 转发或独立 TLS 反向代理；非回环监听必须显式传入 `--behind-tls-proxy`，该模式使用 Secure 会话 Cookie。业务站点与管理端是独立服务。

Linux 系统服务安装脚本：

```sh
sudo bash scripts/install-linux.sh /path/to/pqs-server /path/to/dist
```

脚本安装编译依赖、创建低权限 `pqs` 账号及 systemd 单元。默认管理入口仅监听回环地址，不接管已有宝塔、网站或数据库，不自动开放防火墙。CentOS 历史发行版及完整生产隔离尚未通过本轮验收，不能直接据此声明生产就绪。

## 验证

```sh
cargo test -p pqs-core
npm run build

# 启动隔离测试面板（终端一）
cargo build -p pqs-core --bin pqs-server
python3 scripts/test-server.py

# 真正下载 / 构建运行环境并验收（终端二）
python3 scripts/install-test-runtimes.py
python3 scripts/integration-test.py --database
npm test

# 官方 ACME 客户端下载、摘要及命令兼容性验证
cargo test -p pqs-core install_lego_cli -- --ignored --nocapture
```

测试数据与随机测试密码位于被 Git 忽略的 `.pqs-test/`。测试结果见 [acceptance-results.json](docs/acceptance-results.json)，实际页面截图见 [docs/screenshots](docs/screenshots)。0.2.0 的真实前后端验收见 [workspace-acceptance-results.json](docs/workspace-acceptance-results.json) 和 [交付记录](docs/DELIVERY_REPORT_0.2.0.md)。

## 打包

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
npm run tauri build -- --target universal-apple-darwin --bundles app,dmg

# Windows x64 安装程序（NSIS），需在 Windows 上执行
npm run package:windows
```

GitHub Actions 配置了 Windows、macOS、Ubuntu 的核心测试和桌面构建；流水线通过只表示对应构建 / 测试通过，不代替真实系统运行时与历史版本兼容验收。

第三方运行环境遵循其上游许可。源码和下载包来自对应上游渠道；管理器自身代码尚未声明开源再许可，不能把公开仓库等同于允许任意再分发。
