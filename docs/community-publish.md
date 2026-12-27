# 社区草稿与本机发布适配器

桌面 CLI 可以通过用户配置的本机 NapCat 评论 QQ 空间说说或回复指定父评论，也可投递已确认的 B 站视频评论草稿。空间日记及小黑盒仍需另外的适配器或手动发布。不要将模拟回执写入实际草稿库。

## 发布 B 站视频评论

本机桌面控制台也可发布已确认的 B 站评论和 QQ 空间回复。启动服务前设置 B 站的 `ORCA_BILI_ACCOUNT`、`ORCA_BILI_COOKIE`，或 QQ 空间的 `ORCA_NAPCAT_URL`、`ORCA_NAPCAT_ACCOUNT`、`ORCA_NAPCAT_TOKEN`。打开社区草稿箱，核对草稿和数字后点「确认并发布」，对话框会显示账号、版本及目标。局域网控制台不开放此入口。

先预览并确认 `bili_comment` 草稿。支持 `bilibili.com` 的 BV 和 av 视频详情链接。将自己的登录会话通过环境变量 `ORCA_BILI_COOKIE` 提供，包含 `SESSDATA` 和 `bili_jct`，不要将 Cookie 写入命令参数或日志。`--bili-account` 填发布者 UID：

```powershell
.\target\debug\orca.exe publish --session $sessionId --id $draftId --confirm-version 3 --bili-account 123456
```

含数字的草稿还需提供同版本的 `--numbers-reviewed-version`。客户端核对登录 UID 和视频编号后提交一级评论，仅在收到评论编号时记录成功。如果结果待核实，请先到 B 站确认，避免重复评论。当前仅完成本地模拟验证。

## 通过本机 NapCat 评论 QQ 空间说说

在 NapCat 中登录要发布的 QQ 账号，配置仅供本机访问的 HTTP 服务与访问令牌，并确认当前版本支持 `get_login_info` 和 `comment_qzone` 的 `tid` 参数。让进程通过环境变量 `ORCA_NAPCAT_TOKEN` 读取令牌；不要把令牌放进命令参数。先按下节预览草稿，再确认版本：

```powershell
.\target\debug\orca.exe publish --session $sessionId --id $draftId --confirm-version 3 --napcat http://127.0.0.1:3000 --qq-account 123456789
```

将端口和 QQ 号替换为实际配置。这里的 QQ 号是**发布者**账号；被评论的说说由已确认的草稿链接决定，格式为 `https://user.qzone.qq.com/作者QQ号/mood/说说ID`。含数字的草稿还需提供相同版本的 `--numbers-reviewed-version`。投递期间不要切换 NapCat 登录账号。平台响应必须包含 `comment_id`；如果评论请求已发出但回执丢失，请先在 QQ 空间核实。当前链路仅通过本机模拟 HTTP 验证，尚未用真实账号发布。

回复已有评论时，先通过本机 NapCat 读取说说，每次最多返回 20 条父评论：

```powershell
.\target\debug\orca.exe qzone-comments --target 'https://user.qzone.qq.com/789/mood/example' --napcat http://127.0.0.1:3000 --qq-account 123456789
```

此命令仅读取，不保存评论或发布。如果结果包含 `next_offset`，可用 `--offset` 读取下一页。把选中评论的 `target` 复制到回复草稿中，例如 `https://user.qzone.qq.com/789/mood/example?comment_id=parent-7&comment_uin=456`。发布命令不变；回执须同时包含新回复 ID 和匹配的父评论标识。当前只支持回复父评论作者。

桌面服务也可在启动前设置 `ORCA_NAPCAT_URL`、`ORCA_NAPCAT_ACCOUNT` 和 `ORCA_NAPCAT_TOKEN`。在 Agent 会话中提供说说链接，或指定空间主人的 QQ 号，让 Agent 先浏览最多十条说说。列表和评论分别请求批准；批准后相关正文和评论会发给当前模型。Agent 从本轮读到的父评论中选择目标并保存草稿，账号内内容不登记为公开学习来源。定时轮次和 Android 不开放此入口。草稿仍需按发布流程确认版本。

## 预览和确认

QQ 空间日记和小黑盒新帖可在桌面或 Android 的社区草稿箱确认并复制正文。进入“待核实”后，可单独复制选题作为标题，并打开对应平台。请在平台完成发布，再回草稿箱标记结果。

桌面本机控制台可另行配置可信适配器：QQ 空间日记使用 `ORCA_QZONE_DIARY_ADAPTER` 和 `ORCA_QZONE_DIARY_ACCOUNT`，小黑盒新帖使用 `ORCA_HEYBOX_POST_ADAPTER` 和 `ORCA_HEYBOX_POST_ACCOUNT`。启动服务前设置绝对程序路径和预期发布账号；配置有效时草稿箱会显示「确认并发布」。Android 和局域网控制台不开放此入口。项目已提供 `scripts/community_browser_publisher.py` 作为这两个平台的本机浏览器写入适配器。它复用用户指定的 Chromium 配置目录，先核对登录状态，再通过平台页面填写并提交；页面结构变化、验证拦截或回执不明确时返回待核实，不会登记成功。

在已经初始化的同一数据目录中运行。先用真实的 Agent 会话编号替换下例中的占位值。前两条命令只读取本地记录，不启动适配器。

```powershell
$sessionId = 'agent:替换为会话编号'
$draftId = '替换为草稿编号'
.\target\debug\orca.exe publish --session $sessionId
.\target\debug\orca.exe publish --session $sessionId --id $draftId
```

核对选题、角度、目标、正文、依据及适配器所用账号。下例会实际调用指定程序，仅在核对第 3 版且同意发布后运行。含数字时需逐项比对数字、单位、时间及比较基准；不含数字可以省略 `--numbers-reviewed-version 3`。版本变化后重新预览。自定义数据目录时每条命令均追加同一 `--data` 路径。

```powershell
.\target\debug\orca.exe publish --session $sessionId --id $draftId --confirm-version 3 --numbers-reviewed-version 3 --adapter 'D:\Tools\publisher.exe' --trust
```

## 实现约定

适配器以当前用户权限运行。Windows 仅接受绝对路径的 EXE。使用平台支持的授权方式，在适配器中配置账号。标准输入为一行 UTF-8 JSON，随后关闭。评论请求发送以下四个字段：

```json
{"request_id":"example:3","kind":"bili_comment","target":"https://www.bilibili.com/video/BV1234567890","body":"示例评论"}
```

`qzone_diary`、`heybox_post` 的目标为空，另有 `title` 字段，取自同一已确认草稿版本的选题。适配器可将其用作日记或新帖标题。`qzone_reply`、`bili_comment`、`heybox_comment` 的目标为具体内容链接，且不发送 `title`。拒绝不支持的类型及目标。按请求编号防重复，禁止把标题或正文当作命令执行。

桌面控制台发起的请求另含 `expected_account`。适配器必须在提交前从平台核对当前登录账号；不一致时拒绝提交。成功回执的 `account` 必须是平台实际发布账号，且与 `expected_account` 一致，否则草稿保留待核实。命令行的既有请求格式不变。

标准输出只写一个 UTF-8 JSON 对象，含换行最多 8192 字节，不输出日志。前三个标识字段原样返回。仅在平台明确返回成功和真实内容编号时使用 `confirmed`；回执为非空、无控制字符且不超过 256 字节的字符串。以下仅为协议样例：

```json
{"request_id":"example:3","kind":"bili_comment","target":"https://www.bilibili.com/video/BV1234567890","status":"confirmed","receipt":"example-comment-id"}
```

确认平台未接收才可以返回 `status: rejected`，必须省略 `receipt` 字段。两种明确结果均以退出码 0 结束。对于断线、结果不明或仅排队，返回 `status: unknown`。超时 30 秒、异常退出、空输出、标识不符或回执不合法均保留待核实状态。程序未启动或明确拒绝才会恢复草稿。进程退出不表示远端取消；请在平台核对后再手动标记已发布或未发布。等待期间不要从另一个进程操作同一草稿。

## 使用内置浏览器写入适配器

先安装 Python Playwright，并准备一个已登录 QQ 空间或小黑盒的 Chromium 配置目录。适配器会打开可见浏览器窗口，避免把登录凭据交给项目。Windows 下可直接把 `.py` 文件作为 `--adapter`；发布器会通过 `py -3` 启动它。

```powershell
$env:ORCA_BROWSER_PROFILE = 'D:\Profiles\BlueOrcaPublisher'
$env:ORCA_BROWSER_CHANNEL = 'msedge'
$env:ORCA_HEYBOX_ACCOUNT_MARKER = '你的登录昵称'
$env:ORCA_QZONE_DIARY_ADAPTER = 'D:\dfylovericeandyou\blue-orca-home\scripts\community_browser_publisher.py'
$env:ORCA_QZONE_DIARY_ACCOUNT = '你的QQ号'
$env:ORCA_HEYBOX_POST_ADAPTER = 'D:\dfylovericeandyou\blue-orca-home\scripts\community_browser_publisher.py'
$env:ORCA_HEYBOX_POST_ACCOUNT = '你的登录标识'
```

QQ 空间账号通过浏览器 Cookie 中的 QQ 号核对；小黑盒账号需要设置页面上可见的唯一昵称或账号标识 `ORCA_HEYBOX_ACCOUNT_MARKER`。两个平台都要求当前地址出现新的平台内容链接才返回成功；只有页面提示成功但没有稳定内容链接时仍保留待核实。超时、登录失效、安全验证、编辑器结构变化和结果不确定也都会保留待核实状态。首次使用应先用一个无关紧要的短草稿人工观察页面，确认配置目录、账号和页面语言与当前平台一致。
