# Core owns this process. Only a pending task ID can start a command here.
param([string]$JcRoot, [switch]$JcInvoke)
# A dot-sourced script file catches `exit N` at its file boundary while
# sharing the shell scope. Keep the submitted command entirely in memory.
if ($JcInvoke) {
    try {
        . ([scriptblock]::Create($jcBody + "`n" + '$jcOk = $?'))
    } catch {
        $jcOk = $false
        $global:LASTEXITCODE = 1
        $_.ToString()
    }
    return
}
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
# A blocked Read-Host cannot pump PowerShell events. Poll independently and
# also check synchronously before every write, including the completion flag.
try {
    Add-Type -ErrorAction Stop -TypeDefinition @'
using System;
using System.IO;
using System.Text;
using System.Threading;
public sealed class JcCapture {
    readonly string path;
    readonly UTF8Encoding utf8 = new UTF8Encoding(false, true);
    readonly object gate = new object();
    FileStream stream;
    Timer timer;
    public JcCapture(string path) {
        this.path = path;
        try {
            if (IsPrivate()) return;
            stream = new FileStream(path + ".capture", FileMode.CreateNew, FileAccess.Write, FileShare.Read | FileShare.Delete, 65536);
            timer = new Timer(Check, null, 100, 100);
        } catch { if (stream != null) Drop(); }
    }
    bool IsPrivate() {
        try { File.GetAttributes(path + ".private"); return true; }
        catch (FileNotFoundException) { return false; }
        catch { return true; }
    }
    void Check(object unused) {
        lock (gate) {
            if (stream == null) return;
            try {
                if (IsPrivate()) Drop();
                else stream.Flush();
            } catch { Drop(); }
        }
    }
    void Drop() {
        timer?.Dispose();
        try { stream?.Dispose(); } catch { }
        stream = null;
        try { File.Delete(path + ".capture"); } catch { }
    }
    public void Line(string line) {
        lock (gate) {
            if (stream == null) return;
            try {
                if (File.Exists(path + ".private") || stream.Position + utf8.GetByteCount(line) + 1 > 100L * 1024 * 1024) { Drop(); return; }
                byte[] bytes = utf8.GetBytes(line);
                stream.Write(bytes, 0, bytes.Length);
                stream.WriteByte(10);
            } catch { Drop(); }
        }
    }
    public void Finish(bool complete) {
        lock (gate) {
            if (stream == null) return;
            timer.Dispose();
            try {
                stream.Dispose();
                if (!complete || IsPrivate()) { Drop(); return; }
                File.WriteAllText(path + ".captured", "");
                stream = null;
            } catch { Drop(); }
        }
    }
}
'@
    $jcCanCapture = $true
} catch { $jcCanCapture = $false }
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
    $jcSink = if ($jcCanCapture) { [JcCapture]::new($jcPath) }
    $jcDrained = $false
    try {
        $global:LASTEXITCODE = 0
        # An explicit exit skips the status capture, including `exit 0`.
        $jcOk = $null
        # Direct host writes, progress rendering and partial prompts bypass the
        # line formatter. Keep the original display path and decline full output.
        if (!$jcCanCapture -or $jcBody -match '(?i)\bConsole\s*\]|\$Host\s*\.|\bWrite-(Host|Progress)\b|-NoNewline\b|\bOut-(Host|Default)\b') {
            . $PSCommandPath $JcRoot -JcInvoke | Out-Default
        } else {
            . $PSCommandPath $JcRoot -JcInvoke *>&1 |
            Microsoft.PowerShell.Utility\Out-String -Stream -Width ([Math]::Max(80, $Host.UI.RawUI.BufferSize.Width)) |
            Microsoft.PowerShell.Core\ForEach-Object {
                [Console]::WriteLine($_)
                if ($null -ne $jcSink) { $jcSink.Line($_) }
            } -End { $jcDrained = $true }
        }
        $jcCode = if ($null -eq $jcOk) { $LASTEXITCODE } elseif ($jcOk) { 0 } elseif ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
    } catch {
        [Console]::WriteLine($_.ToString())
    } finally {
        if ($null -ne $jcSink) { $jcSink.Finish($jcDrained) }
    }
    [Console]::WriteLine("`nJC_END_$jcId")
    [IO.File]::WriteAllText("$jcPath.tmp", "$jcCode`n$($PWD.ProviderPath)")
    [IO.File]::Move("$jcPath.tmp", "$jcPath.done")
}
