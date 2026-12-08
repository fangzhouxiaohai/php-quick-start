# 安装包

当前版本为 [0.2.4 测试版](https://github.com/fangzhouxiaohai/php-quick-start/releases/tag/v0.2.4)。

- `php-quick-start-0.2.4-windows-x64-setup.exe`：Windows x64 NSIS 安装程序，本机 Windows 11 x64 构建，已做静默安装 / 卸载检查。
- 0.2.3 及更早版本的 macOS Universal 安装包保留在仓库中；0.2.4 的 macOS 安装包尚未在本轮环境（Windows）构建。

安装包未包含运行环境，PHP / Nginx / MySQL / Redis 仍按需下载。Windows 的 Redis 使用官方源码的 Windows 兼容构建（第三方发布），详情见 README 与 docs/DELIVERY_REPORT_0.2.4.md。

Windows 未签名，Mac 采用 ad-hoc 签名且未公证。完整功能与验收边界见 README 和 docs/IMPLEMENTATION_STATUS.md。

从仓库根目录运行 `shasum -a 256 -c artifacts/SHA256SUMS` 校验仓库内安装包。发布页的 SHA256SUMS 使用附件文件名，应在附件所在目录校验。
