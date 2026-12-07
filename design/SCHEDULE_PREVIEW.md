# 计划任务页效果图

生成方式：内置 imagegen。静态概念图；任务运行结果、日期和周期为示例。与先前四图保持相同方向，正式设计时统一标题栏与侧栏。

文件：[05-scheduled-tasks.png](mockups/05-scheduled-tasks.png)

展示内容：SSL 续期系统任务、定时备份、框架调度、PHP 脚本，支持启停、立即执行及运行记录；证书申请与续期行为以 DEVELOPMENT_PLAN.md 为准。

## 生成提示词

```text
Use case: ui-mockup. ONE high fidelity desktop browser administration screenshot for product PHP Quick Start. Landscape 16:10, straight-on full UI, no device frame, no poster, no outside decorations. Consistent premium practical software design: graphite #18222e sidebar 210px, near white #f6f7f9 main workspace, white panels, blue #2875ed buttons, crisp readable simplified Chinese sans-serif text, fine gray separators, 8px corners, no gradients or glows. Minimal browser address bar https://panel.example.com. Sidebar brand PHP Quick Start with blue bracket icon. Navigation 项目 / 运行环境 / 数据库 / 计划任务 (selected blue) / 日志 / 设置 / 服务器. Footer CentOS Stream 10 green 已连接. Main breadcrumb 服务器 / 计划任务, right 管理员. Main heading 计划任务, prominent blue + 新建任务 button upper right. Toolbar search 搜索任务, two dropdowns 全部类型 and 全部项目. Main wide professionally aligned table columns 任务名称, 类型, 关联项目, 执行周期, 下次执行, 状态, 操作. Four rows:
1 SSL 证书续期检查, small subtle tag 系统, type 证书续期, project 商城后台, 每日两次, 今天 20:18, green 已启用, actions 立即执行 and ellipsis.
2 商城数据库备份, type 数据库备份, project 商城后台, 每天 02:00, 明天 02:00, green 已启用, actions 立即执行 ellipsis.
3 Laravel 调度, type 框架命令, project 商城后台, 每分钟, 今天 14:33, green 已启用, actions 立即执行 ellipsis.
4 清理临时文件, type PHP 脚本, project 企业官网, 每周日 03:00, dash, gray 已暂停, actions 启用 ellipsis.
First row lightly blue selected. Under table lower half show selected task detail in flat clean two columns. Left 60 percent heading SSL 证书续期检查 small 系统 tag and enabled toggle. Definition rows 证书域名 shop.example.com, 证书机构 Let's Encrypt, 验证方式 HTTP-01, 证书状态 green 有效, 自动续期 green 已启用, 时区 Asia/Shanghai. Plain compact no explanatory paragraph. Right 40 percent section 最近执行, green 检查完成, timestamp 今天 08:18, log details 证书有效，尚未进入续期窗口, 次次? MUST use correct 下次检查 今天 20:18, two understated buttons 查看日志 and 管理证书. Bottom thin status bar 调度服务运行中 green and 当前时区 Asia/Shanghai. No arbitrary product version number, no giant KPI cards, no explanatory slogans. All text render accurately. Interface is a static preview, use coherent mock data. Focus powerful but simple native-feeling project tool.
```
