# Windows 本地翻唱

使用已安装且能在本机独立完成推理的 Applio。需要包含 core.py 的安装目录、对应环境的 python.exe、自己的 RVC 音色模型（.pth）、已分离的人声 WAV。伴奏必须与人声从同一时间点开始。使用与模型匹配的索引时追加 --index 参数。只使用可信的本机程序和模型。

图形入口：在项目根目录运行 `powershell.exe -NoProfile -STA -File .\scripts\windows-rvc.ps1`，默认使用 `target\debug\orca.exe`。其他安装位置可在命令末尾加 `-Orca "D:\程序\orca.exe"`。选好文件后先点“检查环境”，通过后点“开始转换”。两步都需要指定尚不存在的输出文件。窗口不保存输入路径，任务进行时请等待完成。

命令行入口：

```powershell
.\target\debug\orca.exe rvc --applio D:\Applio --python D:\Applio\env\python.exe --model D:\music\me.pth --vocals D:\music\vocals.wav --backing D:\music\instrumental.wav --pitch 0 --output D:\music\cover.wav
```

在上面的命令末尾加 `--check` 可预检。预检会导入本地 Applio，检查文件非空、干声和伴奏是否为可读的单声道或立体声 WAV、有无静音或非有限采样、输出目录能否创建临时目录，以及推理函数是否接受当前参数。预检不调用推理函数，不生成输出文件。通过后移除 `--check` 执行转换。模型权重、索引匹配和实际音色仍需通过真实转换验证。

输出目录必须已存在，文件名必须是新的。省略 --backing 只导出转换后的人声。--pitch 支持 -24 至 24 半音。引擎使用 RMVPE 和 ContentVec；需要 Applio 的 core.run_infer_script 接口及 numpy、soundfile、scipy。若版本不兼容，先检查函数参数和本机推理环境。当前入口不自动分离音轨、不训练音色、不向 QQ 发送音频。

本地合成测试：用装有上述三个音频依赖的 Python 运行 `crates/bo-cli/tests/rvc_smoke.py target/debug/orca.exe`。模拟引擎仅回传输入干声，测试不代表真实音色推理验收。


### 验证实际干声转换

在项目根目录用 Applio 的 Python 运行下例。选一段本人有权使用、没有伴奏且至少一秒的清晰人声。使用新文件名，失败时保留已生成的文件供检查。

```powershell
.\target\debug\orca.exe rvc --help
& 'D:\Applio\env\python.exe' crates/bo-cli/tests/rvc_acceptance.py --orca target/debug/orca.exe --applio D:\Applio --model D:\music\me.pth --vocals D:\music\vocals.wav --output D:\music\converted-test.wav
```

脚本先预检，再以零移调转换干声，抽样比较时长和归一化波形。原样复制、仅改变音量或明显截断不会通过。延迟、噪声或其他处理也可能造成波形变化，因此必须对照原声试听，确认音色符合本人模型、咬字清晰且没有漏句，再进行伴奏混音。
