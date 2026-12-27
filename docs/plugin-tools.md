# 开发 Core Wasm 工具插件

适用于 `api = 1`、`plugin_api.revision >= 3`。同一份 `plugin.toml` 用于 Android、桌面和 Agent。工具运行时仍是独立 Wasm 实例，无需把插件源码加入宿主工程。

## 试用和打包

直接在插件管理页导入[任务卡示例包](../crates/bo-plugin/examples/task/package.json)。`preview` 输入标题即可运行；授予 `kv` 后选 `save`，输入标题和优先级，保存后用 `last` 读回。`last` 仅能手动调用。示例只在插件本地保存最近一张卡片，不会发出提醒。

从[示例清单](../crates/bo-plugin/examples/task/plugin.toml)和[模块](../crates/bo-plugin/examples/task/plugin.wat)开始。另建一个目录，使用自己的小写 ID，放入 `plugin.toml`，再放入 `plugin.wat` 源码或编译好的 `plugin.wasm`，二选一。清单入口始终填写 `plugin.wasm`。在仓库根目录执行：

```powershell
cargo run --locked -q -p bo-plugin --example pack -- --dir "D:\my-plugin" | Set-Content -Encoding utf8 my-plugin.json
```

Linux 可用 `cargo run --locked -q -p bo-plugin --example pack -- --dir ./my-plugin > my-plugin.json`。重建随附样例时，把 `--dir 路径` 换成 `task`、`inspect` 或 `echo`。外部清单保留原始 UTF-8 字节，限 16 KiB，编译后的模块限 256 KiB。打包会按本机平台检查清单、模块导入和导出，不安装或执行工具。摘要只校验完整性，不证明来源可信。

## 声明工具

以下片段添加到已有清单末尾；每个工具对应 `run` 的一个从 0 开始的下标，顺序由 `[[tools]]` 决定。

```toml
[[tools]]
name = "label"
description = "生成标签"
input_format = "json"
permissions = []
agent = true
[tools.schema]
type = "object"
required = ["title"]
[tools.schema.properties]
title = { type = "string", title = "标题", minLength = 1, maxLength = 80 }
copies = { type = "integer", title = "份数", minimum = 1, maximum = 20 }
```

每个插件支持 1～16 个工具。JSON 工具只接收一层对象，`properties` 必填，空对象适用于无参数工具。最多 16 个字段；字段名以英文字母开头，仅含英文字母、数字和下划线，最长 48 字符。`required` 只能列出已声明的字段，不得重复。未声明的字段一律拒绝，`additionalProperties` 只允许 `false`。工具参数和字段的 `title`、`description` 各限 256 字节，不含控制字符。

| 字段 | 支持的约束 |
| --- | --- |
| `string` | `minLength`、`maxLength` 按 Unicode 码点计，默认 0～4096，不允许 NUL。`enum` 支持 1～32 个互异的非空白选项，每项最多 128 字节 |
| `integer` | JSON 整数，`minimum`、`maximum` 为包含端点的整数 |
| `number` | 有限数字，`minimum`、`maximum` 可为小数。两类数字的绝对值均不得超过 9007199254740991 |
| `boolean` | JSON `true` 或 `false`，非字符串。可选字段留空表示不提交，和 `false` 不同 |

不支持嵌套、数组、任意引用、默认值和未知校验关键字。Agent 直接提交字段对象，不套 `input`；受信任客户端的 `plugin_run.input` 则是该对象序列化后的字符串。宿主再次校验，传给 Wasm 的是紧凑 JSON，不保证原始空格或字段顺序。输入上限 16 KiB，Agent 的原始函数参数另受 8 KiB 限制。

## Wasm 接口

模块不依赖 WASI，不允许启动函数。导出 `memory`（至少 1 页）和 `run(tool_index:i32, input_len:i32)->i32`。从地址 32768 读取 UTF-8，结果写在地址 0，返回字节长度（不超过 32768）。负数表示失败。每次运行最多使用 8 MiB 内存、64 次宿主调用、200 万 fuel 和 2 秒。

也可导入 `bo.argument_get(key_ptr:i32,key_len:i32,out_ptr:i32,capacity:i32)->i32` 按键读取本次提交的单个字段。字符串返回原始 UTF-8，布尔值和数字返回 JSON 字面量；成功返回字节数，缺失或文本工具返回 `-1`，容量不足返回 `-2`。先检查返回值再复制。此调用不需要额外授权，也不能读取设置或其他调用的参数。`bo.host_query` 查询 `api` 可发现其他导入与资源限制。

## 权限和迁移

- 插件顶层 `permissions` 是权限上限，支持 `kv`、`config` 和 `net:https://精确小写域名`。工具的 `permissions` 只能取其子集，省略表示继承，空数组表示无权限。这些是可选能力，不会自动授予。`plugin_list` 的 `tools[].granted` 只包含该工具可申请且用户已授予的权限。实际使用仍取本次许可与宿主策略的交集。
- `agent = false` 仅允许手动执行。普通聊天不注册工具；Agent 在授权、风险和上下文预算允许时才注册。即使标为 `safe` 或会话开启完整权限，插件调用仍逐次审批。字段说明会发送给模型，不应写入隐私数据。
- 原文本插件无需修改。省略 `input_format` 或声明 `text` 时仍传原始字符串，Agent 继续使用 `{"input":"文本"}`。旧清单中的对象 schema 不会被自动改成 JSON 工具。要迁移，显式设置 `input_format = "json"`，同步修改模块解析逻辑并提升插件版本。旧宿主不识别新增清单字段，请先升级宿主；插件更新后须重新授权。

## 后台任务事件契约

插件可以在清单中声明最多 8 个后台任务。每个任务引用一个已有工具；宿主只会在任务由宿主调度并领取有效租约后调用它：

```toml
[[tasks]]
name = "watch"
tool = "check_updates"
```

`schedule_task`、`claim_due_tasks`、`run_task`、`finish_task` 和 `cancel_task` 是宿主 Rust API，不是 Wasm 导入，也不会被模型或插件直接调用。安排任务时必须匹配插件声明的任务名；运行时只授予该工具已获用户授权的权限。插件停用、升级、卸载或撤销权限会取消活动任务。

宿主把任务 payload 作为工具输入 JSON 调用。工具输出必须是以下版本化对象，不能在此阶段直接发消息或执行其他副作用：

```json
{"version":1,"result":{"checked":true},"next":{"event_id":"poll-2","due_at_ms":1800000000000,"payload":{"cursor":"abc"}}}
```

`next` 可以为 `null` 表示完成。下一次唤醒时间必须在当前时刻后 1 秒至 30 天；事件 ID 在活动任务中唯一。相同事件的租约过期重领会保留事件 ID，插件应按事件 ID 幂等处理。宿主在完成并保存下一步后才释放当前任务租约。

目前已提供任务存储、租约、单次受控执行 API，以及宿主进程存活期间的轮询 worker。它每 2～10 秒检查一次到期任务；平台后台唤醒、任务管理 UI、订阅样板及主动投递仍未接入。应用进程被系统停止后不会准点唤醒，不能据此认为移动端具备可靠后台定时能力。
