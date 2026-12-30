# OneBot v11 仅交互模式与扩展 API

在桌面本机控制台的「设置」或 Android 的「对话设置」切换运行模式。默认是「内核」：聊天和现有 QQ 渠道使用内置 Agent。「仅交互」将应用聊天及已启用渠道接收的消息交给外部 OneBot 客户端；应用继续管理界面、附件和会话记录。仅交互模式不运行内置对话 Agent、角色生成、会话日记重试和计划，暂停后台插件任务与 QQ 渠道的内置语音合成和转写。独立的手动媒体功能仍可使用。

切换前结束在途对话。切到「仅交互」后，设置本机端口（默认填 `9271`）和访问令牌，再点击「启动网关」。模式会保存，网关与令牌只在本次进程内有效；重启或桌面退出控制台后需重新启动网关。选用随机令牌，例如 `node -e "console.log(require('node:crypto').randomBytes(32).toString('base64url'))"`。启动后向连接端提供相同令牌。

网关地址为 `ws://127.0.0.1:9271/onebot/v11/ws`，采用 OneBot v11 正向 WebSocket。请在握手时发送 `Authorization: Bearer <token>`。目前支持一个客户端，监听在本机回环地址。

跨设备时，启动网关后展开「内网穿透（SSH）」，填写已有中转服务器的域名或 IPv4 地址、SSH 用户名、SSH 端口和中转端口，再点击「生成连接配置」。在网关设备的终端运行第一条命令（Android 可用 Termux），在 Agent 设备运行第二条。两条命令运行期间，Agent 使用页面生成的地址和原网关令牌。如果 Agent 就运行在中转服务器上，并且中转端口与网关端口相同，可以省略第二条命令，直接使用生成的连接地址。

中转服务器须允许 SSH TCP 转发，并保持 `GatewayPorts no`（OpenSSH 默认值），使中转端口只对服务器本机开放。Agent 设备上的监听端口与网关端口相同，需要在 Agent 设备上可用。页面只生成配置，不会连接服务器、不保存 SSH 密码或私钥，也不会把网关令牌写进命令。

## 反向 WebSocket

当 Agent 电脑有公网入口时，可让手机主动连电脑。先把电脑端适配器切到反向监听（见[配置示例](../external-plugins/onebot-agents/README.md#电脑监听手机主动连接)），再从应用的仅交互模式选择「反向 WebSocket」，填写电脑的 `wss://` 地址和相同令牌。手机无需开放入站端口。连接中断后应用会重试；点「停止网关」结束连接和重试。启动参数只在当前进程内有效。

应用握手时发送 `Authorization: Bearer <token>`、`X-Self-ID: 10000` 和 `X-Client-Role: Universal`。同一连接收发事件和动作，消息与扩展 API 和正向模式一致。应用只允许本机 `127.0.0.1` 使用明文 `ws://`，电脑端公网入口须使用受信任证书的 `wss://`。

## OneBot 标准部分

- 支持 `get_login_info`、`get_status`、`get_version_info`、`get_friend_list`、`get_group_list`、`send_private_msg` 和私聊 `send_msg`。名单为空；应用不是 QQ 账号，也不提供加好友、群管理或主动群发接口。
- 应用或 QQ 渠道消息发送成 `post_type: "message"`、`message_type: "private"` 事件，使用文本段和可选图片段。每轮分配临时数字 `user_id`，与 `message_id` 相同。回复时传回该 `user_id`，不能用固定的 `self_id`。长期会话键见 `bo.get_context`。
- 回复支持一个非空文本消息，可用文本段数组；不支持图片、语音及任意主动消息。一次有效回复即结束本轮，重复、超时或取消后的回复无法投递。请求的 `echo` 在响应原样返回。发送接口成功表示网关已接收回复，不代表 QQ 已确认送达。
- 等待上限 180 秒；连接断开会结束等待，无自动重放。同一原始会话的本地轮次排队处理。仅交互模式不支持在生成中追加消息。

```json
{"action":"send_private_msg","params":{"user_id":10001,"message":[{"type":"text","data":{"text":"你好"}}]},"echo":"reply-1"}
```

## 扩展 API v1

沿用 WebSocket 动作封装 `{ "action": "…", "params": {…}, "echo": "…" }`。所有按轮访问的动作都要求本轮事件的 `message_id`，仅在等待期间有效。成功响应为 `status: "ok"`、`retcode: 0` 和 `data`；错误响应为 `status: "failed"`，常见返回码 `1400`（参数错误）、`1404`（不支持或已失效）、`1408`（队列满）、`1500`（网关不可用）。

| 动作 | 参数 | 返回或效果 |
| --- | --- | --- |
| `bo.get_capabilities` | 无 | `{version: 1, actions: [...]}` |
| `bo.get_context` | `message_id` | `session_id`（本机配置内稳定的会话键）、`channel`（`app` 或 `qq`）、`attachment_count` |
| `bo.get_attachment` | `message_id`, `index`（从零开始） | `{mime, data}`，`data` 是标准 Base64，上限 12 MiB；`orca:` 图片段值是引用提示，不能当作 URL 下载 |
| `bo.progress` | `message_id`, `text`（最多 4096 字节） | 给应用当前轮的界面追加预览文本；预览不写入聊天历史，最终回复会替换预览，QQ 不投递预览 |
| `bo.fail` | `message_id` | 主动结束本轮并显示通用的 Agent 失败提示 |

取消和超时时，网关尽可能发送 `post_type: "notice"`、`notice_type: "bo.turn_closed"` 和 `message_id`。客户端应停止该轮工作；无论客户端是否收到通知，网关都拒绝迟到回复。接口不开放既有聊天全文、人格提示、模型密钥、任意本地文件或通用管理命令。连接端只会收到新提交的消息及其选定附件。

三个适配器的配置和安装方式见 [外部 Agent 适配器](../external-plugins/onebot-agents/README.md)。
