# syake-editor comint スパイク: pwsh の OSC 133（シェル統合）
# pwsh -NoLogo -NoProfile -NoExit -File このファイル で起動する
$global:__syake_last = $null
function global:prompt {
    $ok = $?
    $code = $global:LASTEXITCODE
    $e = [char]27; $bel = [char]7
    $s = ''
    $h = Get-History -Count 1
    if ($h -and $h.Id -ne $global:__syake_last) {
        $global:__syake_last = $h.Id
        $c = if ($ok) { 0 } elseif ($code) { $code } else { 1 }
        $s += "$e]133;D;$c$bel"
    }
    $loc = Split-Path -Leaf $executionContext.SessionState.Path.CurrentLocation.ProviderPath
    $s += "$e]133;A$bel" + "PS $loc> " + "$e]133;B$bel"
    $s
}
if (Get-Command PSConsoleHostReadLine -ErrorAction SilentlyContinue) {
    $global:__syake_readline = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__syake_readline
        [Console]::Write("$([char]27)]133;C$([char]7)")
        $line
    }
}
