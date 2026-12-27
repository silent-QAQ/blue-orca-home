# Windows PowerShell 5.1 or PowerShell 7. Dot-source to test argument construction without a desktop.
param([string]$Orca = (Join-Path $PSScriptRoot '..\target\debug\orca.exe'))
function Get-OrcaVoiceArguments([hashtable]$Fields, [int]$Pitch, [bool]$CheckOnly) {
    if ($Pitch -lt -24 -or $Pitch -gt 24) { throw '升降调超出范围' }
    $items = @('rvc')
    foreach ($key in 'applio','python','model','index','vocals','backing','output') {
        $value = ([string]$Fields[$key]).Trim()
        if (!$value -and $key -in 'index','backing','python') { continue }
        if (!$value -or $value -match '["\r\n]') { throw "请检查 $key 路径" }
        $path = [IO.Path]::GetFullPath($value)
        if ($key -eq 'output') {
            if (Test-Path -LiteralPath $path) { throw '输出文件已存在，请换一个新文件名。' }
            if (![IO.Directory]::Exists([IO.Path]::GetDirectoryName($path))) { throw '输出目录不存在' }
        } elseif ($key -eq 'applio') {
            if (![IO.File]::Exists([IO.Path]::Combine($path,'core.py'))) { throw '请选择含 core.py 的 Applio 目录' }
            $path = [IO.Path]::Combine($path,'.')
        } elseif (![IO.File]::Exists($path)) { throw "文件不存在：$path" }
        $items += "--$key", $path
    }
    $items += '--pitch', [string]$Pitch
    if ($CheckOnly) { $items += '--check' }
    return $items
}
function Start-OrcaVoice([string]$Exe, [string[]]$Arguments) {
    if (![IO.File]::Exists($Exe)) { throw '找不到 orca.exe，请检查 -Orca 参数。' }
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Exe
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardError = $true
    $info.RedirectStandardOutput = $true
    $info.StandardErrorEncoding = [Text.Encoding]::UTF8
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    # All fields above reject embedded quotes. No command interpreter is invoked.
    $info.Arguments = ($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
    $child = [Diagnostics.Process]::Start($info)
    return @{ child=$child; stdout=$child.StandardOutput.ReadToEndAsync(); stderr=$child.StandardError.ReadToEndAsync() }
}
function Stop-OrcaVoice([hashtable]$Pending) {
    $child=$Pending.child
    if ($child.HasExited -or $Pending.cancelled) { return }
    if ($child.GetType().GetMethod('Kill',[type[]]@([bool]))) {
        $child.Kill($true)
    } else {
        # Windows PowerShell 5.1 lacks Process.Kill(entireProcessTree).
        $killer=New-Object Diagnostics.ProcessStartInfo
        $killer.FileName=[IO.Path]::Combine([Environment]::SystemDirectory,'taskkill.exe')
        $killer.Arguments='/PID ' + $child.Id + ' /T /F'
        $killer.UseShellExecute=$false
        $killer.CreateNoWindow=$true
        $operation=[Diagnostics.Process]::Start($killer)
        try {
            if (!$operation.WaitForExit(4000)) { throw '停止请求超时' }
            if ($operation.ExitCode -ne 0 -and !$child.HasExited) { throw '引擎仍在运行' }
        } finally { $operation.Dispose() }
    }
    $Pending.cancelled=$true
}
if ($MyInvocation.InvocationName -eq '.') { return }
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[Windows.Forms.Application]::EnableVisualStyles()
$Orca = [IO.Path]::GetFullPath($Orca)
$form = New-Object Windows.Forms.Form
$form.Text = '蓝鲸 · 本地翻唱'
$form.ClientSize = New-Object Drawing.Size(740,550)
$form.StartPosition = 'CenterScreen'
$form.Font = New-Object Drawing.Font('Microsoft YaHei UI',10)
$form.AutoScaleMode = 'Font'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
function Add-VoiceControl($type,$label,$x,$y,$w,$h) {
    $c=New-Object "Windows.Forms.$type"
    $c.Text=$label
    $c.SetBounds($x,$y,$w,$h)
    $form.Controls.Add($c)
    return $c
}
$null=Add-VoiceControl Label '选择本机 Applio、本人音色和已授权的独立干声。伴奏需从同一时间点开始。' 18 15 710 30
$boxes=@{}
$files=[ordered]@{applio='Applio 目录';python='解释器（可选）';model='本人音色';index='索引（可选）';vocals='干声';backing='伴奏（可选）';output='输出到新文件'}
$filters=@{python='Python|python.exe';model='RVC|*.pth';index='Index|*.index';vocals='WAV|*.wav';backing='WAV|*.wav';output='WAV|*.wav'}
$y=50
foreach ($key in $files.Keys) {
    $null=Add-VoiceControl Label $files[$key] 18 ($y+3) 145 30
    $boxes[$key]=Add-VoiceControl TextBox '' 165 $y 465 30
    $pick=Add-VoiceControl Button '选择…' 640 ($y-2) 80 31
    $pick.Tag=$key
    $pick.Add_Click({
        $field=$this.Tag
        if ($field -eq 'applio') { $dlg=New-Object Windows.Forms.FolderBrowserDialog }
        elseif ($field -eq 'output') { $dlg=New-Object Windows.Forms.SaveFileDialog; $dlg.OverwritePrompt=$false; $dlg.DefaultExt='wav' }
        else { $dlg=New-Object Windows.Forms.OpenFileDialog }
        try {
            if ($field -ne 'applio') { $dlg.Filter=$filters[$field]; $dlg.RestoreDirectory=$true }
            if ($dlg.ShowDialog($form) -eq 'OK') {
                $boxes[$field].Text=if ($field -eq 'applio') { $dlg.SelectedPath } else { $dlg.FileName }
            }
        } finally { $dlg.Dispose() }
    })
    $y+=42
}
$null=Add-VoiceControl Label '升降调（半音）' 18 348 145 30
$tune=Add-VoiceControl NumericUpDown '0' 165 345 85 30
$tune.Minimum=-24
$tune.Maximum=24
$check=Add-VoiceControl Button '检查环境' 425 341 135 36
$run=Add-VoiceControl Button '开始转换' 570 341 150 36
$status=Add-VoiceControl TextBox '' 18 392 702 140
$status.Multiline=$true
$status.Height=140
$status.ScrollBars='Vertical'
$status.ReadOnly=$true
$status.Text='解释器留空时使用 Applio 目录下的 env\python.exe。检查环境不会生成音频。'
$timer=New-Object Windows.Forms.Timer
$timer.Interval=300
$jobState=@{active=$null}
function Set-VoiceBusy([bool]$busy) {
    foreach ($c in $form.Controls) { if ($c -ne $status) { $c.Enabled=!$busy } }
}
function Invoke-VoiceJob([bool]$only) {
    if ($jobState.active) { return }
    try {
        $values=@{}
        foreach ($k in $boxes.Keys) { $values[$k]=$boxes[$k].Text }
        $params=Get-OrcaVoiceArguments $values $tune.Value $only
        $jobState.active=Start-OrcaVoice $Orca $params
        $jobState.check=$only
        $jobState.output=$values.output
        Set-VoiceBusy $true
        $status.Text=if ($only) { '正在检查环境…' } else { '正在转换，请等待引擎完成…' }
        $timer.Start()
    } catch { $status.Text=$_.Exception.Message }
}
$check.Add_Click({ Invoke-VoiceJob $true })
$run.Add_Click({ Invoke-VoiceJob $false })
# Closing the monitor must not interrupt a WAV rename or kill an unrelated process.
$form.Add_FormClosing({
    param($sender,$e)
    if (!$jobState.active) { return }
    $e.Cancel=$true
    if ($jobState.active.child.HasExited) { return }
    if ($jobState.confirming) { return }
    $jobState.confirming=$true
    $pending=$jobState.active
    try {
        $reply=[Windows.Forms.MessageBox]::Show($form,
            '要停止当前任务吗？未完成的结果不会作为成功处理。若文件已经生成，请先检查后再重试。',
            '停止翻唱任务', [Windows.Forms.MessageBoxButtons]::YesNo,
            [Windows.Forms.MessageBoxIcon]::Question, [Windows.Forms.MessageBoxDefaultButton]::Button2)
        if ($reply -eq 'Yes' -and [object]::ReferenceEquals($pending,$jobState.active) -and !$pending.child.HasExited) {
            Stop-OrcaVoice $pending
            $status.Text='正在停止任务，请等待进程退出。'
        }
    } catch { $status.Text='未能停止任务：' + $_.Exception.Message }
    finally { $jobState.confirming=$false }
})
$timer.Add_Tick({
    $task=$jobState.active
    if (!$task -or !$task.child.HasExited -or !$task.stdout.IsCompleted -or !$task.stderr.IsCompleted) { return }
    $timer.Stop()
    try {
        if ($task.cancelled) {
            $status.Text='已停止。请检查输出目录，确认是否已有成品或临时文件。'
        } elseif ($task.child.ExitCode -ne 0) {
            $log=($task.stdout.Result + "`r`n" + $task.stderr.Result).Trim()
            $status.Text='未完成：' + $log.Substring([Math]::Max(0,$log.Length-2500))
        } elseif ($jobState.check) { $status.Text='预检通过。音色效果仍需实际转换后试听。' }
        elseif ([IO.File]::Exists($jobState.output.Trim())) { $status.Text='已生成：' + $jobState.output }
        else { $status.Text='没有找到生成的音频。' }
    } finally { $task.child.Dispose(); $jobState.active=$null; Set-VoiceBusy $false }
})
try { $null=$form.ShowDialog() } finally { $timer.Dispose(); $form.Dispose() }
