# 安装包

当前版本为 [0.2.3 测试版](https://github.com/fangzhouxiaohai/php-quick-start/releases/tag/v0.2.3)。

- `php-quick-start-0.2.3-windows-x64-setup.exe`：Windows x64 NSIS 安装程序。
- `php-quick-start-0.2.3-macos-universal.dmg`：Intel / Apple Silicon 双架构，最低 macOS 12。打开后拖入 Applications。

旧版本安装包与发布记录保留。Windows 包通过 Windows runner 构建和安装检查后发布；当前构建进度以 Actions 为准。

Windows 未签名，Mac 采用 ad-hoc 签名且未公证。完整功能与验收边界见 README 和 docs/IMPLEMENTATION_STATUS.md。

从仓库根目录运行 `shasum -a 256 -c artifacts/SHA256SUMS` 校验仓库内安装包。发布页的 SHA256SUMS 使用附件文件名，应在附件所在目录校验。
