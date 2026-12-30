# Linux 工具桥接

Android 可通过 Termux 调用一个 MCP stdio 服务，或直接加载一个或多个 DeepSeek Harness 独立工具插件。模型只接收已启用的工具说明、参数定义和本轮调用结果。手动试用的回执只显示在工具页。

## 手机首次配置

1. 在「Linux 运行环境 → Termux」下载并安装 [Termux 官方 APK](https://github.com/termux/termux-app/releases)。下载沿用应用更新的 GitHub 加速开关，发布信息和 SHA-256 来自官方。首次打开 Termux 完成初始化。已从其他渠道安装时，Android 可能因签名不同拒绝覆盖。
2. 在 Termux 运行 `pkg install python coreutils` 和 `mkdir -p ~/.config ~/.termux`。修改 `~/.termux/termux.properties` 中的 `allow-external-apps = true` 并运行 `termux-reload-settings`。
3. 在「工具桥接」点击「安装或更新内置桥接脚本」，按提示允许应用运行 Termux 命令，再点一次安装。它只写入 `~/.local/bin/orca-linux-bridge` 和 `~/.local/bin/orca-dsh.mjs`。此权限允许应用在 Termux 运行命令，白名单仅限制桥接请求，不能隔离插件自身代码。
4. 按下面任一示例编辑 Termux 的 `~/.config/orca-linux-bridge.json`。点击「连接并列出工具」会启动服务或运行插件的初始化代码，只配置可信文件。点击工具名可手动试用。
5. 打开「聊天和 Agent 可调用以上工具」。设置中的工具权限为「关闭」时不会提供工具，「按需确认」时每次显示名称和参数，「完全允许」时模型可直接调用。选用支持函数调用的聊天模型，保持主界面在前台。关闭开关、重新连接或结束应用进程会清除授权。配置或插件入口文件变化后要重新连接；依赖文件和 MCP 可执行文件不在配置摘要内。

## 原样加载 Harness 工具

安装 Node.js 24 或更新版本（Termux 可用 `pkg install nodejs-lts`）。在插件目录安装其依赖，示例使用 `npm install @deepseek-ai/dsh-tools@0.4.0-rc.2`。将[官方教程](https://github.com/deepseek-ai/deepseek-harness/blob/c66d0951286d8351e85186dc50d660ae2703ba4c/docs/user/develop/basic/tool.md)的 greet 示例保存为 `~/plugins/greet.ts`，依赖应从此文件所在目录可解析。

~~~json
{"plugins":[{"path":"~/plugins/greet.ts","config":{}}],"allow":["greet"]}
~~~

手动参数填 `{"name":"Ada"}`，或聊天发送“调用 linux_greet 向 Ada 问好”。支持导出 apply(ctx, config)、通过 ctx.tools.register 注册、返回文本的工具。每次请求都会重新加载。支持 Node 可直接加载的 JS 和可擦除类型的 TS；需编译的项目请指向编译好的入口。需要界面、会话、宿主事件、执行策略、远程主机或常驻状态的扩展需要完整 Harness 环境。

## MCP 服务

~~~json
{"argv":["/absolute/path/to/mcp-server","--stdio"],"allow":["search"]}
~~~

把首项换成可执行文件绝对路径，其余为固定参数，不使用 shell 展开。模型调用只支持已有结构化校验器认可的对象（最多 16 个字符串、数值或布尔字段），复杂参数可手动试用。每轮最多 8 次 Linux 调用。定时计划和 OneBot 不开放该桥接。停止等待不撤销已执行的操作，Termux 命令限时 30 秒，单条消息最多 32 KiB。

## 桌面 Linux 命令行验证

使用相同配置文件，在项目目录执行：

~~~sh
printf '%s\n' '{"method":"list_tools"}' | timeout -k 2s 30s python3 tools/orca-linux-bridge.py
printf '%s\n' '{"method":"call_tool","name":"greet","args":{"name":"Ada"}}' | timeout -k 2s 30s python3 tools/orca-linux-bridge.py
ORCA_TEST_GREET="$HOME/plugins/greet.ts" python3 tools/test_linux_bridge.py -v
~~~
