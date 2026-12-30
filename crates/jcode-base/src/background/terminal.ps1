# Core owns this process. Only a pending task ID can start a command here.
param([string]$JcRoot, [switch]$JcInvoke)
# A dot-sourced script file catches `exit N` at its file boundary while
# sharing the shell scope. Keep the submitted command entirely in memory.
if ($JcInvoke) {
    . ([scriptblock]::Create($jcBody + "`n" + '$jcOk = $?')) | Out-Default
    return
}
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
while ($null -ne ($jcId = [Console]::ReadLine())) {
    if ($jcId -cnotmatch '^[a-f0-9]{32}$') { continue }
    $jcPath = [IO.Path]::Combine($JcRoot, $jcId)
    if (![IO.File]::Exists("$jcPath.pending")) { continue }
    [IO.File]::Move("$jcPath.pending", "$jcPath.active")
    $jcBody = [IO.File]::ReadAllText("$jcPath.active")
    [IO.File]::Delete("$jcPath.active")
    [Console]::WriteLine("PS $pwd> $jcBody")
    [Console]::WriteLine("JC_BEGIN_$jcId")
    $jcCode = 1
    try {
        $global:LASTEXITCODE = 0
        # An explicit exit skips the status capture, including `exit 0`.
        $jcOk = $null
        . $PSCommandPath $JcRoot -JcInvoke
        $jcCode = if ($null -eq $jcOk) { $LASTEXITCODE } elseif ($jcOk) { 0 } elseif ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
    } catch {
        [Console]::WriteLine($_.ToString())
    }
    [Console]::WriteLine("`nJC_END_$jcId")
    [IO.File]::WriteAllText("$jcPath.tmp", "$jcCode`n$($PWD.ProviderPath)")
    [IO.File]::Move("$jcPath.tmp", "$jcPath.done")
}
