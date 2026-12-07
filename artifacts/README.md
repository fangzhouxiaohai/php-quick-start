# 安装包

- `php-quick-start-0.1.0-windows-x64-setup.exe`：Windows x64 NSIS 安装程序。
- `php-quick-start-0.1.0-macos-universal.dmg`：Intel / Apple Silicon 双架构，最低 macOS 12。打开后将应用拖入 Applications。

[GitHub 发布页](https://github.com/fangzhouxiaohai/php-quick-start/releases/tag/v0.1.0) 提供相同安装包和独立校验文件。

此版本为 0.1.0 测试版。Windows 未签名；Mac 采用 ad-hoc 签名，尚未进行 Apple Developer ID 签名、公证。功能与已知边界见仓库 README 和 docs/IMPLEMENTATION_STATUS.md。

从仓库根目录运行 `shasum -a 256 -c artifacts/SHA256SUMS` 校验仓库内安装包。发布页的 SHA256SUMS 使用附件本身的文件名，应在附件所在目录校验。
