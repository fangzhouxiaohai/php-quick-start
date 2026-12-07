# 0.1.0 测试版交付记录

日期：2026-12-07（Asia/Shanghai）。完整计划尚未全部实现，逐项状态见 [IMPLEMENTATION_STATUS.md](IMPLEMENTATION_STATUS.md)。

## 本机验证

| 项目 | 结果 |
| --- | --- |
| Rust 核心测试 | 17 项通过；1 项联网测试默认忽略并单独执行通过 |
| 官方 lego 客户端 | 下载、SHA256、v5.9.0 run CLI 兼容验证通过 |
| 浏览器交互 | Playwright 5 项通过 |
| 实际服务集成 | PHP-FPM、Nginx、MySQL、数据库读写/备份/重启保留、任务执行全部通过，详见 acceptance-results.json |
| Mac 原生界面 | 系统目录选择、导入、设置保存、确认启动、Safari 打开真实 PHP 页面、手动停止通过 |
| Universal 构建 | x86_64 + arm64；本机只实际运行 Apple Silicon |
| 应用校验 | codesign --verify --deep --strict 通过 |
| DMG 校验 | hdiutil verify 通过；SHA256 见 artifacts/SHA256SUMS |

安装包：`artifacts/php-quick-start-0.1.0-macos-universal.dmg`。应用仅 ad-hoc 签名，未 Developer ID 签名、公证。

## 验收边界

本轮未执行 Windows / Linux / Intel Mac 真机验收，未执行公网 CA 真实签发及自动续期，未覆盖全部框架和历史环境组合。CI 运行结果应以仓库 Actions 的实际状态为准。公开仓库中的测试数据仅为验收结果与截图，不包含本机密码、加密主密钥或数据库。
