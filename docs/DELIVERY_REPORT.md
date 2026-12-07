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

## Windows 与发布页

- [完整 CI：7 个构建 / 测试任务均通过](https://github.com/fangzhouxiaohai/php-quick-start/actions/runs/47806773605)。覆盖 Windows、macOS、Ubuntu 22.04 / 24.04 核心测试和服务器构建，以及 Windows / macOS / Ubuntu 桌面打包。
- Windows x64 NSIS 安装包在 Windows runner 上通过静默安装、应用进程保持运行、SQLite 后端初始化及静默卸载检查。尚未进行人工 GUI 全流程和 PHP / MySQL 等运行时的 Windows 端实际验收。
- [发布流程通过](https://github.com/fangzhouxiaohai/php-quick-start/actions/runs/47808153415)，[v0.1.0 预发布](https://github.com/fangzhouxiaohai/php-quick-start/releases/tag/v0.1.0) 包含 Windows EXE、Mac Universal DMG 和 SHA256SUMS。
- 已从公开发布页实际下载双端安装包并校验摘要；Mac 包与仓库内包一致。Windows 包同时保存到 artifacts/。
- v0.1.0 标签指向已通过全部 CI 的 4e5cfab；后续交付记录提交仅增加安装包与验收文档。
