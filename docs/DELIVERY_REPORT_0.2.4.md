# 0.2.4 Windows Redis 兼容构建与启动链路修复

日期：2026-12-09（Asia/Shanghai）。环境：Windows 11 x64，Rust 1.98.1，Node.js 24.21.0。

## 一、问题

Windows 客户端导入 `D:\yewu\RuoYi-Thinkphp\backend` 后点击启动，任务“启动 backend”失败：

```
Windows 上的精确官方 Redis 版本需要 WSL / 容器；当前版本请连接外部 Redis，
不能把非官方 redis-server.exe 当作官方版本
```

本机既没有 WSL 发行版，也没有 Docker，`6379/6380` 无监听，PATH 中没有 `redis-server`，因此原提示给出的“连接外部 Redis”没有可执行路径，项目无法启动。

## 二、根因

1. `projects::plan()` 对 `needs_redis` 的项目把 Redis 列为必需组件，`start()` 会为未安装组件调用 `runtime::install()`。
2. `runtime::install_windows()` 的 `"redis"` 分支只有一句 `anyhow::bail!`，没有任何安装实现。
3. 报错文案指向“外部 Redis”，但项目级外部 Redis 配置与外部实例登记都没有落地，形成死路。

按真实流程继续验证时又暴露三个 Windows 专有缺陷（详见 [设计方案](DESIGN_0.2.4_WINDOWS_REDIS.md)）：Redis 参数被 POSIX 规则重写、Nginx 临时目录未创建、网站根目录带 `\\?\` 前缀导致 404。

## 三、修改

| 文件 | 修改 |
| --- | --- |
| `crates/core/src/runtime.rs` | 新增 `windows_redis_release()` 与 `windows_redis_releases()`；Redis 分支改为下载官方源码的 Windows x64 兼容构建，按系列取最高补丁，使用发布页 SHA-256 校验；来源标注为“官方源码的 Windows 兼容构建（第三方）”；失败提示改为中文可操作文案 |
| `crates/core/src/projects.rs` | 新增 `redis_args()`，配置与数据目录改用相对路径；启动前创建 Nginx 临时目录；`nginx_config()` 去掉 `\\?\` 前缀；计划面板 Redis 文案改为“下载安装（Windows 兼容构建）” |
| `crates/core/src/services.rs` | 独立 Redis 实例配置改相对 `dir "data"`、参数改相对 `redis.conf`；Nginx 实例创建临时目录 |
| 版本号 | `package.json`、`package-lock.json`、`src-tauri/tauri.conf.json`、两个 `Cargo.toml`、`Cargo.lock` 升到 0.2.4 |
| `.github/workflows/release.yml` | macOS 安装包不存在时只发布 Windows 安装程序，不再直接失败 |

## 四、验证

| 项目 | 命令 / 方式 | 结果 |
| --- | --- | --- |
| 核心测试 | `cargo test -p pqs-core --locked` | 38 通过、0 失败、2 项联网诊断忽略（原 31 项，本次新增 7 项） |
| TDD 红灯 | 先写用例再实现 | 实现前 10 处编译错误（函数不存在），实现后全部转绿 |
| 真实安装 | 通过 `runtime::install(..., "redis", "7.4")` 安装到本机数据目录 | 得到 `runtimes/redis-7.4/redis-server.exe`，`--version` 为 `Redis server v=7.4.11`，SHA-256 与发布页一致（`ec6299...a2a9`） |
| 协议 | `redis-cli PING` / `SET` / `GET` | `PONG`、`OK`、`ok` |
| 端到端 | 最小 PHP 项目（composer 依赖 predis）走完整启动链路 | 项目状态 `running`，`http://localhost:8099/` 返回 200，页面输出 `redis=ok pong=PONG value=ok host=127.0.0.1 port=6381 driver=redis` |
| 独立实例 | `services::create` + `operate(start/stop)` | 端口监听成功，停止后回收，记录已清理 |
| 前端构建 | `npm run build` | `vue-tsc` 与 `vite build` 通过 |
| 打包 | `npm run tauri -- build --bundles nsis` | `target/release/bundle/nsis/PHP Quick Start_0.2.4_x64-setup.exe`，5.02 MiB |
| 安装包 | 静默安装 `/S /D=<临时目录>` 后卸载 | 安装退出码 0，主程序与卸载程序存在，卸载退出码 0，目录已清理 |

安装包已复制为 `artifacts/php-quick-start-0.2.4-windows-x64-setup.exe`，SHA-256 `8e39a2f4e84721110cc7d37a4cb86a165692c85af2f51986be653f1912444167`，并写入 `artifacts/SHA256SUMS`。

## 五、用户项目仍存在的独立问题

在本机对 `D:\yewu\RuoYi-Thinkphp\backend` 继续验证时，Redis 一步已通过，随后在数据库初始化处失败：

```
数据库初始化未完成；已保留现有数据，请检查日志与表结构后再操作:
error returned from database: 1136 (21S01): Column count doesn't match value count at row 1
```

用官方 `mysql.exe` 直接导入同一份 `sql/ry_20260417.sql` 复现：

```
ERROR 1136 (21S01) at line 71: Column count doesn't match value count at row 1
```

原因是该项目的 `sys_user` 表定义新增了生成列 `user_name_active`（第 21 列），而 `insert into sys_user values(...)` 只给了 20 个值。这是项目自身 SQL 种子脚本的缺陷，不属于本仓库代码；修复需要在两条 `insert into sys_user` 语句末尾补 `DEFAULT` 或改为显式列名插入。本轮未改动该项目的业务文件。

本轮验收产生的实例目录、临时数据库、`.env` 与验收任务记录均已清理，未改动项目源代码与既有业务数据。

## 六、范围与边界

- Windows 兼容构建由第三方基于 Redis 官方源码编译，只提供 x64；需要 Redis 官方发行包的用户仍可登记 WSL、容器或远程实例。
- 安装摘要来自 GitHub Releases API，本地不维护每个版本的固定哈希表。
- 本轮未在 macOS 上构建安装包，也未做安装后的 GUI 复测；Windows 安装包由本机构建后入库。
