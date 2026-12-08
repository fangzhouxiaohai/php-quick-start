# 0.2.4 设计方案：Windows 启动 backend 因 Redis 失败

日期：2026-12-09（Asia/Shanghai）。按全局规范执行：先定位、再设计、再写用例、再实现、最后以实测输出验收。

## 一、现象

Windows 客户端导入 `D:\yewu\RuoYi-Thinkphp\backend` 后点击启动，任务“启动 backend”失败：

```
Windows 上的精确官方 Redis 版本需要 WSL / 容器；当前版本请连接外部 Redis，
不能把非官方 redis-server.exe 当作官方版本
```

项目记录（本机 `%LOCALAPPDATA%\php-quick-start\app.sqlite`）：

- 名称 `backend`，路径 `\\?\D:\yewu\RuoYi-Thinkphp\backend`，PHP 8.4、端口 8081、`needs_mysql=true`、`needs_redis=true`、`redis=7.4`、`redis_port=6380`。
- 已登记运行环境：PHP 8.4.28、Nginx 1.30.8、MySQL 8.4.13.1；Redis 无任何登记项。
- 失败任务 5 条：`启动 backend` 2 条、`安装 redis 8.12 / 8.2 / 7.4` 各 1 条，错误文本完全一致。

## 二、根因

1. `crates/core/src/projects.rs` 的 `plan()` 在 `needs_redis` 为真时把 Redis 列为必须组件，`start()` 对 `installed=false` 的组件逐个调用 `runtime::install()`，因此 Redis 未安装会直接进入安装流程。
2. `crates/core/src/runtime.rs` 的 `install_windows()` 对 `"redis"` 分支只有一句 `anyhow::bail!`，没有实现任何安装路径。
3. 该 `bail` 的错误信息把用户引向“连接外部 Redis”，但当前版本既没有项目级外部 Redis 配置，也不能登记一个可用的 Windows Redis，用户没有任何可行操作路径。
4. 结果：只要 Windows 上的项目需要 Redis，启动必然整体失败，连 PHP、Nginx、MySQL 也无法启动。

补充事实（本机核验）：系统已启用 WSL 但没有任何发行版（`wsl -l -v` 提示未安装），无 Docker，`6379/6380` 端口无监听，PATH 中没有 `redis-server`。因此“改用外部 Redis”在本机同样不可执行。

## 三、方案比较

| 方案 | 可执行性 | 代价与风险 | 结论 |
| --- | --- | --- | --- |
| 仅保留报错，要求外部 Redis | 本机无任何 Redis，用户无法继续 | 功能等于不可用 | 不采用 |
| 自动安装 WSL 发行版并在其中运行 Redis | 需要管理员权限、下载发行版、可能重启 | 无法无人值守，安装后仍需用户确认；本轮无法实测 | 不采用（保留为后续可选后端） |
| 使用 Redis 官方源码的 Windows 兼容构建（MSYS2 编译，第三方维护发布） | 本机实测可下载、可运行、可读写 | 需明确标注“非官方发行包”，并用 GitHub 提供的 SHA-256 校验 | 采用 |

选择该方案的依据：`redis-windows/redis-windows` 的产物由 Redis 官方源码编译而成，包含 `redis-server.exe`、`redis-cli.exe` 及运行所需 MSYS2 运行库，解压即用，不需要管理员权限、不需要 WSL 或容器，与本项目“基础流程不依赖 Docker、WSL”的定位一致。项目原有约束是不能把非官方二进制冒充官方发行包，本方案保留该约束：来源字段与计划文案都会明确标注“官方源码的 Windows 兼容构建（第三方）”。

## 四、实施细节

### 4.1 版本解析

新增纯函数 `windows_redis_release(releases, branch)`：

1. 在 GitHub Releases 列表里筛选 `tag_name` 属于所选系列（如 `7.4.*`）的版本。
2. 只接受资产名以 `-Windows-x64-msys2.zip` 结尾的包；忽略 `cygwin` 与 `with-Service` 变体。
3. 取系列内补丁号最高的版本，返回 `(版本号, 下载地址, SHA-256)`，摘要取资产 `digest` 的 `sha256:` 值。
4. 找不到对应系列时返回明确中文错误，并提示可登记外部 Redis。

选 `msys2` 而非 `cygwin` 的原因：MSYS2 构建体积更小、依赖更少，`--version` 与 `PING` 已在本机实测通过。

### 4.2 安装

`install_windows()` 的 `"redis"` 分支改为：

- 调用 GitHub Releases API（`per_page=100`，最多取两页）获得列表；
- 通过 `windows_redis_release()` 确定版本、地址、摘要；
- 复用现有 `download()`（带 SHA-256 校验）、`unzip()`（拒绝路径越界与符号链接）、目录重命名与 `--version` 自检；
- 可执行文件定位为 `prefix/redis-server.exe`；
- `source` 写成 `官方源码的 Windows 兼容构建（第三方）· <url>`。

### 4.2.1 实测发现的三个连带问题（同一启动链路上必须先修）

安装成功后按真实流程启动仍失败，逐个定位后确认都是 Windows 专有缺陷：

1. **Redis 参数被 POSIX 规则重写**。兼容构建按 POSIX 解析命令行，把 `C:\Users\...\redis.conf` 当成相对路径，日志显示
   `can't open config file '/cygdrive/e/dev/php-quick-start/C:\Users\...\redis.conf'`。
   处理：新增 `redis_args()`，以实例目录为工作目录，配置与数据目录只传 `redis.conf`、`redis-data` 相对路径；独立实例的配置改为 `dir "data"`。
2. **Nginx 临时目录未创建**。`nginx -t` 报 `CreateDirectory() ".../temp/proxy_temp" failed (3: The system cannot find the path specified)`。
   处理：启动前创建 `client_temp`、`fastcgi_temp`、`temp/proxy_temp`、`temp/uwsgi_temp`、`temp/scgi_temp`，独立实例同样处理。
3. **网站根目录带 Windows 扩展长度前缀**。`std::fs::canonicalize` 返回 `\\?\D:\...`，写入配置后变成 `root "//?/D:/..."`，Nginx 无法识别，站点返回 404。
   处理：`nginx_config()` 写配置前去掉 `\\?\`（含 `\\?\UNC\`）再统一成正斜杠，并加单元测试固定该行为。

### 4.3 计划文案

`plan()` 中 Redis 在 Windows 未安装时的处理方式显示为“下载安装（Windows 兼容构建）”，让用户在确认方案时就知道装的是什么，不再出现“官方 Windows 发行包”的暗示。

### 4.4 兼容性

安装记录 `version=7.4.11`，`runtime::matches("7.4.11", "7.4")` 为真，`projects.rs` 的启动路径、`services.rs` 的实例管理、`runtime_admin.rs` 的卸载路径均无需改动。

## 五、影响面与回滚

- 改动文件：`crates/core/src/runtime.rs`（Redis 安装分支与解析函数）、`crates/core/src/projects.rs`（Redis 启动参数、Nginx 临时目录与路径前缀、计划文案）、`crates/core/src/services.rs`（独立实例同上）、版本号四处、文档与发行说明。
- 不影响 macOS / Linux 的 Redis 源码构建路径；相对路径与正斜杠写法在 Unix 上等价。
- 回滚方式：还原上述文件即可；已安装的 `runtimes/redis-7.4` 目录可通过“卸载运行环境”移除。

## 六、验证计划

1. 单元测试：系列匹配、最高补丁选择、忽略非 msys2 资产、无匹配系列时的错误文本、Redis 参数不含盘符、Nginx 配置不含扩展长度前缀。
2. 真实安装：在本机数据目录执行 Redis 7.4 安装，检查 `runtimes/redis-7.4/redis-server.exe` 与版本自检。
3. 协议验证：启动实例后 `PING` 返回 `PONG`，`SET/GET` 正常。
4. 端到端：用一个依赖 Redis 的最小 PHP 项目走完整启动链路，站点返回 200 且页面内 Redis 读写成功；同时验证独立 Redis 实例的启停。
5. 打包：Windows NSIS 安装包构建成功后核对文件与摘要。

## 七、已知边界

- Windows 兼容构建由第三方发布，Arm64 Windows 暂不提供，仅 x64。
- 摘要来自 GitHub Releases API，未在本地固定每个版本的哈希表；网络不可达时安装失败并给出中文提示。
- WSL / 容器后端仍未实现，作为需要“精确官方 Redis”的用户的可选路径保留在计划中。
