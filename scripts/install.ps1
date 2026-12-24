# GitHub Releases から syake を取って置く（Windows。docs/concept-r4.md §10-8）。
#   使い方: install.ps1 [版]    版は v0.1.0 の形。無ければ最新
# irm … | iex でも動く（Windows に付いてくる PowerShell 5.1 でも。このファイルを直接動かすなら PowerShell 7）。
# リポジトリが private の間は irm では取れないので、gh（GitHub CLI。gh auth login 済み）で取る。
# 置き場所: %LOCALAPPDATA%\Programs\syake\<書庫の名前>\ に展開し、同じ所の current（ジャンクション）を向ける。
#   PATH には current を加える（自動では加えない）。環境変数 SYAKE_INSTALL_DIR で変えられる
param([string]$Version)

# 関数にする（iex で動かしたときに、設定と変数を利用者のセッションに残さない）
function Install-Syake([string]$Version) {
    $ErrorActionPreference = 'Stop'
    # 5.1 では、進み具合の表示がダウンロードをとても遅くする
    $ProgressPreference = 'SilentlyContinue'

    $repo = 'ponkore/syake-editor'
    $dir = if ($env:SYAKE_INSTALL_DIR) { $env:SYAKE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\syake' }
    $target = switch ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture) {
        'X64' { 'x86_64-pc-windows-msvc' }
        'Arm64' { 'aarch64-pc-windows-msvc' }
        default { throw "$_ の書庫は無い" }
    }
    $current = Join-Path $dir 'current'
    if ((Test-Path $current) -and -not (Get-Item $current).LinkType) { throw "$current がジャンクションではないので、書き換えない" }

    $null = New-Item -ItemType Directory -Force $dir
    # 前に入れ直したときに、動いている syake が使っていて消せなかったもの
    Get-ChildItem $dir -Force -Filter '.old.*' | Remove-Item -Recurse -Force -ErrorAction Ignore
    $id = [guid]::NewGuid().ToString('N')
    $tmp = Join-Path $dir ".tmp.$id"
    $old = Join-Path $dir ".old.$id"
    $null = New-Item -ItemType Directory $tmp
    try {
        if (-not $Version) {
            # releases/latest は、最新の版のページ（…/releases/tag/v0.1.0）へ転送される
            try {
                $res = (Invoke-WebRequest "https://github.com/$repo/releases/latest" -Method Head -UseBasicParsing).BaseResponse
                # PowerShell 7 と 5.1 で、転送された先の URL の場所が違う
                $url = if ($res.RequestMessage) { $res.RequestMessage.RequestUri } else { $res.ResponseUri }
                $Version = $url.Segments[-1]
            }
            catch {
                try { $Version = gh release view --repo $repo --json tagName --jq .tagName } catch { $Version = '' }
            }
            if (-not $Version) { throw '最新の版が分からない' }
        }
        Write-Host "syake $Version（$target）を取る"
        $file = "syake-$($Version -replace '^v')-$target.zip"
        try {
            foreach ($f in $file, "$file.sha256") {
                Invoke-WebRequest "https://github.com/$repo/releases/download/$Version/$f" -OutFile (Join-Path $tmp $f) -UseBasicParsing
            }
        }
        catch {
            try { gh release download $Version --repo $repo --dir $tmp --clobber --pattern $file --pattern "$file.sha256" } catch { }
        }
        if (-not (Test-Path (Join-Path $tmp "$file.sha256"))) { throw "$Version に $target の書庫が無いか、取れない" }

        $zip = Get-Item (Join-Path $tmp $file)
        $want = ((Get-Content "$zip.sha256" -Raw) -split '\s+')[0]
        if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $want) { throw 'SHA256 が合わない' }
        Expand-Archive $zip $tmp
        $name = $zip.BaseName
        $null = & (Join-Path $tmp "$name\syake.exe") --version
        if ($LASTEXITCODE) { throw '取った syake が動かない' }

        # 同じ版を入れ直すときは、古い方をどけてから置く。動いている syake があっても動かせるが、消せない
        # ことがあるので、残りは次のときに消す
        $dest = Join-Path $dir $name
        if (Test-Path $dest) {
            try { Move-Item $dest $old }
            catch { throw "$dest を使っている syake がある。syake kill-all で止めてからやり直す（$($_.Exception.Message)）" }
        }
        Move-Item (Join-Path $tmp $name) $dest
        # ジャンクションだけを消す（中身は消えない）
        if (Test-Path $current) { [IO.Directory]::Delete($current) }
        $null = New-Item -ItemType Junction -Path $current -Target $dest
        Write-Host "置いた: $current → $dest"
    }
    finally { Remove-Item $tmp, $old -Recurse -Force -ErrorAction Ignore }

    if (($env:Path -split ';') -notcontains $current) { Write-Host "$current が PATH に無い。Windows の設定（環境変数）で、ユーザーの Path の先頭に加える" }
    $found = (Get-Command syake -CommandType Application -ErrorAction Ignore | Select-Object -First 1).Source
    if ($found -and $found -ne (Join-Path $current 'syake.exe')) { Write-Host "注意: この端末で syake と打つと、別の場所の $found が動く" }
    Write-Host '動いている古い syake は、syake kill-all で止めて開き直すと新しくなる'
}

Install-Syake $Version
