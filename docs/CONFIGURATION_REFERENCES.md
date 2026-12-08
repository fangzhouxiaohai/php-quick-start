# 配置适配参考

- PHP 8.5 弃用变更：https://www.php.net/manual/en/migration85.deprecated.php
- Laravel 部署：https://laravel.com/docs/deployment
- Symfony Web 配置：https://symfony.com/doc/current/setup/web_server_configuration.html
- Nginx 指令：https://nginx.org/en/docs/dirindex.html
- MySQL 参数：https://dev.mysql.com/doc/refman/8.4/en/server-system-variables.html
- Redis 配置：https://redis.io/docs/latest/operate/oss_and_stack/management/config/

单轮验收确认：PHP 8.5 的 imagedestroy 弃用与 RuoYi 日志对应，ThinkPHP 初始化又会调用 error_reporting(E_ALL)，因此单靠 php.ini 屏蔽弃用不能解决。最终兼容策略识别旧 CaptchaService 中 imagedestroy 与输出缓冲组合，在兼容开关开启且用户选择 PHP 8.5+ 时，以 PHP 8.4 执行该项目，保留用户所选版本；缺少 PHP 8.4 时仍需确认安装。不修改业务源码。最后修正未再执行本地测试；原有 PHP 8.4 样本链路在本轮通过。

框架模板为标准 index.php 入口基线，具体框架代际和项目变体仍按样本记录支持范围。

密码管理参考：[MySQL ALTER USER](https://dev.mysql.com/doc/refman/8.4/en/alter-user.html)、[Redis AUTH](https://redis.io/docs/latest/commands/auth/)、[Redis CONFIG SET](https://redis.io/docs/latest/commands/config-set/)。应用使用专门的密码操作保持凭据和项目连接同步，普通配置回滚不变更访问密码。
