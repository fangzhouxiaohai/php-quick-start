# 0.2.0 交付与验收

日期：2026-12-08（Asia/Shanghai）。本轮用于解决真实 RuoYi 导入失败，并加入环境管理和前后端关联启动。

## 根因与修复

1. PHP 构建缺少 GD、iconv、ZIP、zlib。新增独立完整环境构建与安装后模块验证，保留原有环境。
2. 只看项目宣称的最低 PHP 版本不够，锁定依赖要求 ≥8.4.1。提前检查全部依赖约束（含开发依赖），不兼容时阻止启动并提供采用推荐版本入口。
3. ThinkPHP 不同于通用前端控制器路由，需要专用伪静态参数转发。已通过真实验证码接口验证。
4. RuoYi 使用 `.example.env` 与 `DB_NAME/DB_USER/DB_PASS`。补齐模板、连接字段、Redis 端口、初始化顺序。
5. 个别软件内置 Node.js 没有 npm，不应被当作完整环境复用。新增完整性检查，实际下载官方 Node 24 并校验 SHA256。
6. PHP 配置采用中文字段表单；任务输出独立刷新，新增自动跟随与历史翻看保护；环境卸载限定软件管理目录并保护引用项目及数据。

## 实测

- 核心测试：25 项通过；2 项联网检查默认忽略，PNG 固定源码下载 / 摘要检查单独通过。
- 浏览器：9 项通过，包括真实动态日志、中文配置保存、不兼容 PHP 推荐切换，以及 RuoYi 页面、验证码、前后端停止和数据库重启保留。
- RuoYi：检测 3 个前端，实际启动 `admin-ruoyi`；Nginx + PHP-FPM + MySQL + Redis + Node/Vite 联动；初始化与升级后 23 张数据表；前端 API 代理取得真实验证码图片。
- 使用复制到 `.pqs-test/` 的项目副本验收，前期隔离验收不改写原始目录；随后按原生界面确认方案启动原始项目，生成其环境配置、依赖与数据库，原有 Vite 配置不改写。
- 明细见 [workspace-acceptance-results.json](workspace-acceptance-results.json)，截图见 [screenshots](screenshots)。

## 范围

当前仅验收了 Mac Apple Silicon 上的完整运行时链路；Intel 为交叉编译，Windows / Linux 构建与安装检查以 CI 为准，不能替代运行时真机矩阵。前端适配为 Vite 开发模式，尚未完成生产静态部署及所有前端启动器。自动扩展安装为常用目录，不包含全部 PECL 扩展。Mac 未 Developer ID 签名 / 公证，Windows 未代码签名。公网证书签发 / 续期仍未真实验收。

Mac Universal 安装包已通过双架构、codesign 严格校验及 DMG 完整性校验。本机 Applications 已更新为 0.2.0，旧应用包保留在忽略的测试备份目录。旧记录重新检测已在原生界面验证，可关联 3 个前端并保留手动选择版本；原始项目也已完成实际启动：PHP 8.5、Nginx 1.24、MySQL 8.4、Redis 7.4、Node 24 与 admin-ruoyi 前端联动成功；前端端口 5174，后端端口 8081。

[0.2.0 CI 的 7 个任务均通过](https://github.com/fangzhouxiaohai/php-quick-start/actions/runs/47882474516)，Windows 安装包已发布并从公开地址下载校验。0.2.1 的自动打开功能另见对应交付记录。
