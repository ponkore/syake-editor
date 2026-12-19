# syake の comint（M-x shell）のシェル統合: pwsh / powershell（docs/concept-r4.md §5-6）。
# syake は pwsh -NoLogo -NoExit -File このファイル で起動する（プロファイルは先に読まれる）。
# プロファイルで決めた prompt 関数（oh-my-posh、starship など）をそのまま使い、OSC 133 と OSC 7 で囲む
$global:__syake_last = $null
$global:__syake_prompt = $function:prompt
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
    $loc = $executionContext.SessionState.Path.CurrentLocation
    if ($loc.Provider.Name -eq 'FileSystem') {
        $s += "$e]7;file://localhost/" + ($loc.ProviderPath -replace '\\', '/') + $bel
    }
    $p = if ($global:__syake_prompt) { & $global:__syake_prompt } else { "PS $($loc.ProviderPath)> " }
    $global:LASTEXITCODE = $code
    $s + "$e]133;A$bel" + ($p -join '') + "$e]133;B$bel"
}
# C（コマンドの開始）は、PSReadLine が行を返したときに出す
if (Get-Command PSConsoleHostReadLine -ErrorAction SilentlyContinue) {
    $global:__syake_readline = $function:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
        $line = & $global:__syake_readline
        [Console]::Write("$([char]27)]133;C$([char]7)")
        $line
    }
}
