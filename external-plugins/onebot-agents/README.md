# Blue Orca Home 外部 Agent 适配器

先在应用里切到「仅交互」并启动网关，参阅 [OneBot 接入文档](../../docs/onebot-interaction.md)。同一时刻运行以下一个适配器。需要 Node.js 24 或更高版本。三个适配器共用 `bridge.mjs`，通过 `bo.get_context` 区分会话，通过 `bo.progress` 报告等待状态，通过 `bo.fail` 结束失败轮次。

把 `ORCA_TOKEN` 设成启动网关时填写的随机令牌，端口不是 `9271` 时设置 `ORCA_URL`。不要提交真实令牌。

## 电脑监听，手机主动连接

三个适配器均支持 `ORCA_TRANSPORT=reverse`。其余模型设置和启动命令不变，`ORCA_URL` 在反向模式下不用填写。公网部署示例（PowerShell）：

```powershell
$env:ORCA_TRANSPORT = 'reverse'
$env:ORCA_TOKEN = '<与手机网关相同的随机令牌>'
$env:ORCA_LISTEN_HOST = '0.0.0.0'
$env:ORCA_LISTEN_PORT = '9271'
$env:ORCA_TLS_CERT = 'C:\certs\fullchain.pem'
$env:ORCA_TLS_KEY = 'C:\certs\privkey.pem'
```

启动所选适配器，确保电脑防火墙允许 TCP 9271 入站，并在手机选择「反向 WebSocket」，填入 `wss://agent.example.com:9271/onebot/v11/ws` 和相同令牌。用证书覆盖的实际域名替换示例域名。证书须由应用信任的公开 CA 签发。若用 HTTPS 反向代理终止 TLS，适配器保留默认的 `127.0.0.1:9271` 且不设置证书变量，代理需透传 WebSocket 升级、`Authorization`、`X-Self-ID` 和 `X-Client-Role`。只在本机测试时可用 `ws://127.0.0.1:9271/onebot/v11/ws`。

## ChatGPT（OpenAI API）

在本目录运行 `npm install --omit=optional`，设置 `ORCA_TOKEN`、`OPENAI_API_KEY` 和账户可用的 `OPENAI_MODEL`，然后运行 `npm run chatgpt`。使用官方 Responses API，需要独立的 API 凭据；不会连接 ChatGPT 网页，也不会读取网页会话。支持文本和支持图像输入的模型。适配器在当前进程内按会话保留最近六轮文本，重启后重新建立上下文。

## DeepSeek Harness（DSH SDK）

在本目录运行 `npm install`，确认可加载 `@deepseek-ai/dsh-sdk-client`。先按 [DSH 官方 SDK 文档](https://github.com/deepseek-ai/deepseek-harness/tree/master/packages/sdk/client) 安装可用的 Harness 运行时并配置模型。设置 `ORCA_TOKEN`、绝对路径 `DSH_HOME`、`DSH_PROVIDER` 和 `DSH_MODEL` 后运行 `npm run deepseek-harness`。建议给适配器单独的 Harness 配置。适配器拒绝通过 SDK 发来的额外审批请求。

使用 Harness 会话生成回复，支持当前回合图片。适配器进程重启不会自动恢复会话绑定。当前 DSH SDK 没有按轮终止运行的接口：应用取消后不会收到迟到回复；若要立即终止 Harness 的运行，请退出适配器，让它关闭其持有的 Harness 进程。

## WhaleLife（渠道插件）

把 `whalelife` 子目录复制到 WhaleLife 的 `plugins` 目录，再把 `bridge.mjs` 放入这个复制后的插件目录，与 `plugin.yaml`、`index.ts` 相邻。无需改动 WhaleLife 核心；它的依赖已包含 `ws`。在启动 WhaleLife 的环境中设置 `ORCA_TOKEN`（以及可选的 `ORCA_URL`），按 WhaleLife 的插件加载流程启用 `blue-orca-onebot`。可用插件配置 `persona` 指定已有的 WhaleLife 人格 ID。

该插件使用 WhaleLife 的 `ctx.channels` 注册渠道，以 Blue Orca 会话键划分 WhaleLife 对话。纯文本，关闭此渠道的工具权限；带图消息会结束并显示失败。插件的发送回调等待 OneBot 回执再向 WhaleLife 报告发送成功。
