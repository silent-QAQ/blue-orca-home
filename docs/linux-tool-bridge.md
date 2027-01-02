# Linux 工具桥接

Android 可通过 Termux 调用一个 MCP stdio 服务，或直接加载一个或多个 DeepSeek Harness 独立工具插件。模型只接收已启用的工具说明、参数定义和本轮调用结果。手动试用的回执只显示在工具页。

## 手机首次配置

1. 在「Linux 运行环境 → Termux」下载并安装 [Termux 官方 APK](https://github.com/termux/termux-app/releases)。首次沿用应用更新的加速设置，可单独开关。开启后并行测速，自动选最快或手选优先线路，失败时自动换线重下。页面显示各线路速度、下载百分比和剩余时间。官方查询失败时使用内置 v0.118.3 清单，按官方大小、SHA-256 和包名校验。首次打开 Termux 完成初始化。已从其他渠道安装时，Android 可能因签名不同拒绝覆盖。
2. 在 Termux 运行 `pkg install python coreutils` 和 `mkdir -p ~/.config ~/.termux`。修改 `~/.termux/termux.properties` 中的 `allow-external-apps = true` 并运行 `termux-reload-settings`。
3. 在「工具桥接」点击「安装或更新内置桥接脚本」，按提示允许应用运行 Termux 命令，再点一次安装。它只写入 `~/.local/bin/orca-linux-bridge`、`~/.local/bin/orca-dsh.mjs` 和 `~/.local/bin/orca-bili.py`。此权限允许应用在 Termux 运行命令，白名单仅限制桥接请求，不能隔离插件自身代码。
4. 按下面任一示例编辑 Termux 的 `~/.config/orca-linux-bridge.json`。点击「连接并列出工具」会启动服务或运行插件的初始化代码，只配置可信文件。点击工具名可手动试用。
5. 打开「聊天和 Agent 可调用以上工具」。设置中的工具权限为「关闭」时不会提供工具，「按需确认」时每次显示名称和参数，「完全允许」时模型可直接调用。选用支持函数调用的聊天模型，保持主界面在前台。关闭开关、重新连接或结束应用进程会清除授权。配置或插件入口文件变化后要重新连接；依赖文件和 MCP 可执行文件不在配置摘要内。

### B 站完整命令

推荐 Python 虚拟环境。Linux 桌面在项目根目录运行：

```sh
python3 -m venv .bili-env
.bili-env/bin/python -m pip install bili-agent==1.4.0 typer==0.24.1
ORCA_BILI_PYTHON="$PWD/.bili-env/bin/python" ORCA_BILI_ADAPTER="$PWD/tools/orca-bili.py" orca serve --open
```

工具参数示例：`bili_catalog` 填 `{"prefix":"video watch"}`；`bili_run` 填 `{"arguments":"[\"search\",\"video\",\"Rust\"]"}`。返回 running 时记下 job，稍后用 `bili_job` 传 `{"job":"任务编号"}`，有 next_offset 时将其作为 offset 继续查询。结果在 `~/.local/share/blue-orca-home/bili-jobs/` 明文保存，可能含私信；任务结束后可手动删除对应编号目录。转写和高清抽帧需按参考项目安装 ffmpeg 和配置引擎。图像路径不会自动作为视觉附件传给模型。


Termux 安装 Python 3.10+、bili-agent 和兼容版本的 Typer：

~~~sh
pkg install python
python -m pip install 'typer==0.24.1' 'bili-agent==1.4.0'
~~~

也可以把 `bili-cli-main` 目录复制到 Termux，再安装该目录：`python -m pip install 'typer==0.24.1' ~/bili-cli-main`。配置已有的 MCP bridge：

~~~json
{"argv":["/data/data/com.termux/files/usr/bin/python","/data/data/com.termux/files/home/.local/bin/orca-bili.py","--mcp","--check-ready"],"allow":["bili_catalog","bili_run","bili_job"]}
~~~

首次连接后依次调用 `bili_run` 的 `arguments` `["auth","login"]` 和 `["auth","status"]` 完成扫码登录。登录结果、凭据和限频审计沿用 bili-agent 的本地目录。业务命令通过适配器调用；asr 配置、skills 和 mcp 管理请在终端执行；较慢的请求会返回任务号，使用 `bili_job` 轮询，不要重新提交写入任务。`bili_catalog` 查看当前版本的命令名和参数。Agent 每次执行 `bili_run` 都需确认其显示的命令和参数。图片、音频和视频文件路径是在 Termux 中解释的，二维码图片也需在 Termux 中打开。

桌面控制台使用同一适配器。启动 `orca serve` 前，在该进程环境中设置 `ORCA_BILI_PYTHON` 为已安装 bili-agent 的 Python 绝对路径，`ORCA_BILI_ADAPTER` 为绝对路径 `tools/orca-bili.py`；未设置时不提供 B 站工具。在本机控制台启用工具后即可使用 linux_bili_catalog、linux_bili_run 和 linux_bili_job。局域网服务、定时任务和 OneBot 不提供此入口。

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

## Android 内置命令行

进入 Linux → 命令行，选择「初始化内置环境」。原生 Python 随应用安装，首次下载标准库（Chaquopy Maven Central 3.11.17-0）和 Git 工具源码（GitHub Dulwich 0.22.8、urllib3 2.6.3）。校验及本机自检通过后新建会话。原有会话仍用原 PATH。基础 Shell 无需下载。

可试 `python --version`、`python -c "import sqlite3, ssl"`、`mkdir demo && cd demo && git init && git status`。git 使用 Dulwich 命令语法，运行 `git` 可查看子命令。基础会话不含发行版软件包；进入「发行版」可另装完整工具。

工作目录为 `$HOME`，环境在 `$PREFIX`。工具桥接选择「内置 Python」，按照页面示例配置可信的 MCP stdio 程序，再连接并选择是否授权给聊天。脚本具有应用自身的文件权限。切换环境会断开工具授权。长任务运行时请保留会话。


## 内置发行版（实验性）

初始化基础 Python 后进入 Linux → 发行版，选择 Debian 13 或 Ubuntu 24.04 LTS。x86 32 位仅提供 Debian。镜像来自 termux/proot-distro 发行页，首次安装需联网。系统和工具分两步安装，建议预留 4 GiB。PRoot 与应用共享权限，不是安全隔离容器。

打开 Bash 后用 apt 管理软件。pkg 是 apt 的兼容入口，支持 install、uninstall、update、upgrade、search、files 等，不使用 Termux 软件仓库。点击安装工具后用 `node -v`、`npm -v`、`git --version`、`bili --help` 检查。安装失败可在 Bash 检查软件源、DNS 及 `dpkg --configure -a`，再重试。依赖由发行版仓库和 PyPI 提供，不保证所有架构都有预编译轮子。

在工具桥接页选对应发行版的 B 站助手并连接。连接时会验证 `bili schema` 能正常运行；若启动失败，在对应 Bash 中运行 `bili schema` 查看原因，或返回发行版页面重新安装工具。在同一系统的 Bash 使用 `bili auth login`。聊天授权仅本次运行有效。原生包来自 packages.termux.dev 的 proot、libtalloc、libandroid-shmem，版本及摘要见 tools/proot-pins.json，构建配方见 https://github.com/termux/termux-packages 。


### 手机侧栏「B 站助手」

选择 Debian 或 Ubuntu，点「一键初始化」。这会依次准备内置 Python、下载安装对应架构的 PRoot 系统、安装 B 站命令和 FFmpeg。发行版下载默认并行测速，同一份固定镜像可从 GitHub 官方或其加速线路下载，连接、传输或校验失败会自动换线。发行版页可关闭加速，只用 GitHub。Ubuntu ISO 镜像不能用于这个安装流程。

安装后可生成登录二维码，用哔哩哔哩 App 扫描另一屏幕，或先截图再用相册扫码。确认后点「检查登录状态」。输入 BV/av 号或完整视频链接并选择分 P，可读取字幕、查看弹幕高能时刻，或运行视频理解。视频理解有总览图时会在页面显示。没有可用字幕时，自动转写仍依赖 bili-agent 已配置的转写引擎。

「放入聊天草稿」会加入当前结果及可用的总览图，用户可审阅后再发送。带图分析需要可识图的模型。「允许聊天调用」会接入 B 站工具；模型调用 `bili_run` 仍需逐次确认。
