param([string]$Orca=(Join-Path $PSScriptRoot '..\target\debug\orca.exe'),
      [string]$Python=(Join-Path $PSScriptRoot '..\target\rvc-check\Scripts\python.exe'))
$ErrorActionPreference='Stop'
$Orca=(Resolve-Path -LiteralPath $Orca).Path
$Python=(Resolve-Path -LiteralPath $Python).Path
$fixture=Join-Path ([IO.Path]::GetTempPath()) ('orca 窗口验证 '+[guid]::NewGuid())
$null=New-Item -ItemType Directory -Path $fixture
$source=Join-Path $PSScriptRoot 'windows-rvc.ps1'
$scriptText=[IO.File]::ReadAllText($source)
$end=$scriptText.IndexOf('try { $null=$form.ShowDialog() }')
if ($end -lt 0) {throw '找不到窗口入口'}
function Test-VoiceControls {
    function Wait-VoiceUi {
        $until=[DateTime]::UtcNow.AddSeconds(20)
        while ($jobState.active) {
            if ([DateTime]::UtcNow -gt $until) { throw '窗口未恢复' }
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 30
        }
        if (!$run.Enabled -or !$check.Enabled -or $timer.Enabled) {throw '控件状态未恢复'}
    }
    try {
        $form.ShowInTaskbar=$false
        $form.Opacity=0
        $form.Show()
        $boxes.applio.Text=$fixture
        $boxes.python.Text=$Python
        $boxes.model.Text=Join-Path $fixture 'test.pth'
        $boxes.vocals.Text=Join-Path $fixture 'in.wav'
        $boxes.output.Text=Join-Path $fixture 'out.wav'
        [IO.File]::WriteAllText($boxes.model.Text,'test')
        $core=Join-Path $fixture 'core.py'
        [IO.File]::WriteAllText($core,"import shutil`ndef run_infer_script(**kw):`n    shutil.copyfile(kw['input_path'],kw['output_path'])")
        & $Python -c 'import sys,numpy as np,soundfile as sf; sf.write(sys.argv[1],np.full(16000,0.2),16000)' $boxes.vocals.Text
        if ($LASTEXITCODE -ne 0) {throw '合成样本失败'}
        $check.PerformClick()
        if ($run.Enabled -or !$jobState.active) {throw $status.Text}
        Wait-VoiceUi
        if ($status.Text -notlike '*预检通过*' -or [IO.File]::Exists($boxes.output.Text)) {throw $status.Text}
        $run.PerformClick()
        Wait-VoiceUi
        if (![IO.File]::Exists($boxes.output.Text) -or $status.Text -notlike '*已生成*') {throw $status.Text}
        $run.PerformClick()
        if ($jobState.active -or $status.Text -notlike '*已存在*') {throw '未拒绝覆盖'}
        $boxes.output.Text=Join-Path $fixture 'cancelled.wav'
        [IO.File]::WriteAllText($core,"import time`ndef run_infer_script(**kw): time.sleep(12)")
        $run.PerformClick()
        if (!$jobState.active) {throw $status.Text}
        Stop-OrcaVoice $jobState.active
        Wait-VoiceUi
        if ($status.Text -notlike '*已停止*' -or [IO.File]::Exists($boxes.output.Text)) {throw $status.Text}
        'WinForms preflight, conversion, overwrite refusal and cancellation passed'
    } finally {
        if ($jobState.active) { Stop-OrcaVoice $jobState.active }
        $timer.Dispose()
        $form.Dispose()
    }
}
& ([scriptblock]::Create($scriptText.Substring(0,$end)+'Test-VoiceControls')) -Orca $Orca
