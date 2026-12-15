<!-- 元ファイル: spikes/comint-pty-win-result2.txt（--system-conpty: OS 同梱の ConPTY。修正後の版） -->
## comint のスパイク（PTY ＋ libghostty-vt）

- 環境: windows / x86_64、libghostty-vt 1.0.0、端末の大きさ 100×30
- 「OSC 133」はシェルが付けた印で区切った結果、「カーソル位置で推定」は印を使わず、送る前と後のカーソルの行から区切った結果

pwsh（統合あり）...
### pwsh — 統合あり（OSC 133 を出す設定）

- 起動: `pwsh -NoLogo -NoProfile -NoExit -File C:\Users\me\Projects\syake-editor\spikes\comint-pty\shell\integration.ps1`
- PTY: OS 同梱（kernel32）

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | ○ | 約 537 ms、プロンプト `PS comint-pty>` |
| ASCII の出力（OSC 133） | ○ | 入力 `echo hello` → 出力 `hello` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | ○ | あり |
| 日本語の入力と出力（OSC 133） | ○ | 入力 `echo 日本語テスト` → 出力 `日本語テスト` |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（OSC 133） | ○ | 入力 `echo ①★※─○` → 出力 `①★※─○` |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | ○ | 前景色 rgb(213,78,83) |
| 端末の幅を超える行（折り返しをつなぐ）（OSC 133） | ○ | 入力 `echo abcdefghijabcdefghijabcdefghijabcde…` → 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | ○ | Some(3) |
| 3000 行の出力（OSC 133） | ○ | 3000 行（最初 `1`、最後 `3000`）、259 ms |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、259 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | ○ | `Start-Sleep 30` に Ctrl-C → 約 11 ms で戻った、その後も使える |
| 入力履歴（ブロックの入力の一覧） | ○ | 9 件: `echo hello`, `echo 日本語テスト`, `echo ①★※─○`, `Write-Host RED -Fore…`, `echo abcdefghijabcde…`, `cmd /c exit 3`, `1..3000`, `Start-Sleep 30`, `echo alive` |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 2991、取りこぼし 0 回、写すのにかかった時間の合計 14 ms |

○ 19 / × 0

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
PS comint-pty>echo hello
hello
PS comint-pty>echo 日本語テスト
日本語テスト
PS comint-pty>echo ①★※─○
①★※─○
PS comint-pty>Write-Host RED -ForegroundColor Red
RED
PS comint-pty>echo abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
PS comint-pty>cmd /c exit 3
PS comint-pty>1..3000
PS comint-pty>Start-Sleep 30
PS comint-pty>echo alivealive
PS comint-pty>exit
```

</details>

pwsh（そのまま）...
### pwsh — そのまま（ふだんの設定）

- 起動: `pwsh -NoLogo`
- PTY: OS 同梱（kernel32）
- OSC 133 が無いときの手がかり: プロンプトの最後の行 `PS C:\Users\me\Projects\syake-editor\spikes\comint-pty>`、プロンプトの行数 1

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | ○ | 約 467 ms、プロンプト `PS C:\Users\me\Projects\syake-editor\…` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | － | なし |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | ○ | 前景色 rgb(213,78,83) |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | － | このシェルのプロンプトでは知らせられない（受け取った値: None） |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、202 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | × | `Start-Sleep 30` に Ctrl-C → 約 33 ms で戻った、その後の echo が失敗 |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 2993、取りこぼし 0 回、写すのにかかった時間の合計 13 ms |

○ 10 / × 1

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty>
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> echo hello
hello
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> echo 日本語テスト
日本語テスト
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> echo ①★※─○
①★※─○
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> Write-Host RED -ForegroundColor Red
RED
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> echo abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> cmd /c exit 3
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> 1..3000
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> Start-Sleep 30
PS C:\Users\me\Projects\syake-editor\spikes\comint-pty> echo alivealivePS C:\Users\me\Projects\syake-editor\spikes\comint-pty> exit
```

</details>

cmd（統合あり）...
### cmd — 統合あり（OSC 133 を出す設定）

- 起動: `cmd.exe`
- PTY: OS 同梱（kernel32）

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | ○ | 約 45 ms、プロンプト `C:\Users\me\Projects\syake-editor\spi…` |
| ASCII の出力（OSC 133） | ○ | 入力 `echo hello` → 出力 `hello` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | ○ | あり |
| 日本語の入力と出力（OSC 133） | ○ | 入力 `echo 日本語テスト` → 出力 `日本語テスト` |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（OSC 133） | ○ | 入力 `echo ①★※─○` → 出力 `①★※─○` |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | － | このシェルでは簡単に色を出せないので省略 |
| 端末の幅を超える行（折り返しをつなぐ）（OSC 133） | ○ | 入力 `echo abcdefghijabcdefghijabcdefghijabcde…` → 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | － | このシェルのプロンプトでは知らせられない（受け取った値: None） |
| 3000 行の出力（OSC 133） | ○ | 3000 行（最初 `1`、最後 `3000`）、290 ms |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、290 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | ○ | `ping -n 30 127.0.0.1` に Ctrl-C → 約 5 ms で戻った、その後も使える |
| 入力履歴（ブロックの入力の一覧） | ○ | 8 件: `echo hello`, `echo 日本語テスト`, `echo ①★※─○`, `echo abcdefghijabcde…`, `cmd /c exit 3`, `for /l %i in
(1,1,30…`, `ping -n 30 127.0.0.1`, `echo alive` |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 3011、取りこぼし 0 回、写すのにかかった時間の合計 16 ms |

○ 17 / × 0

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
Microsoft Windows [Version 10.0.26300.10251]
(c) Microsoft Corporation. All rights reserved.
C:\Users\me\Projects\syake-editor\spikes\comint-pty>echo hello
hello
C:\Users\me\Projects\syake-editor\spikes\comint-pty>echo 日本語テスト
日本語テスト
C:\Users\me\Projects\syake-editor\spikes\comint-pty>echo ①★※─○
①★※─○
C:\Users\me\Projects\syake-editor\spikes\comint-pty>echo abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
C:\Users\me\Projects\syake-editor\spikes\comint-pty>cmd /c exit 3
C:\Users\me\Projects\syake-editor\spikes\comint-pty>for /l %i in (1,1,3000) do @echo %i
C:\Users\me\Projects\syake-editor\spikes\comint-pty>ping -n 30 127.0.0.1
127.0.0.1 に ping を送信しています 32 バイトのデータ:
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 の ping 統計:
    パケット数: 送信 = 2、受信 = 2、損失 = 0 (0% の損失)、
ラウンド トリップの概算時間 (ミリ秒):
    最小 = 0ms、最大 = 0ms、平均 = 0ms
Ctrl+C
^C
C:\Users\me\Projects\syake-editor\spikes\comint-pty>echo alive
alive
C:\Users\me\Projects\syake-editor\spikes\comint-pty>exit
```

</details>

cmd（そのまま）...
### cmd — そのまま（ふだんの設定）

- 起動: `cmd.exe`
- PTY: OS 同梱（kernel32）
- OSC 133 が無いときの手がかり: プロンプトの最後の行 `$`、プロンプトの行数 2

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | ○ | 約 67 ms、プロンプト `$` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | － | なし |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | － | このシェルでは簡単に色を出せないので省略 |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | － | このシェルのプロンプトでは知らせられない（受け取った値: None） |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、266 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | ○ | `ping -n 30 127.0.0.1` に Ctrl-C → 約 49 ms で戻った、その後も使える |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 3021、取りこぼし 0 回、写すのにかかった時間の合計 14 ms |

○ 10 / × 0

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
Microsoft Windows [Version 10.0.26300.10251]
(c) Microsoft Corporation. All rights reserved.
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ echo hello
hello
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ echo 日本語テスト
日本語テスト
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ echo ①★※─○
①★※─○
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ echo abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ cmd /c exit 3
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ for /l %i in (1,1,3000) do @echo %i
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ ping -n 30 127.0.0.1
127.0.0.1 に ping を送信しています 32 バイトのデータ:
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 の ping 統計:
    パケット数: 送信 = 2、受信 = 2、損失 = 0 (0% の損失)、
ラウンド トリップの概算時間 (ミリ秒):
    最小 = 0ms、最大 = 0ms、平均 = 0ms
Ctrl+C
^C
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ echo alive
alive
<WIN:C:\Users\me\Projects\syake-editor\spikes\comint-pty>
$ exit
```

</details>

nyagos（統合あり）...
### nyagos — 統合あり（OSC 133 を出す設定）

- 起動: `nyagos --norc`
- PTY: OS 同梱（kernel32）

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | × | 約 14426 ms、プロンプト `` |
| ASCII の出力（OSC 133） | ○ | 入力 `echo hello` → 出力 `hello` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | ○ | あり |
| 日本語の入力と出力（OSC 133） | × | 入力が一致するブロックが無い |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（OSC 133） | × | 入力が一致するブロックが無い |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | － | このシェルでは簡単に色を出せないので省略 |
| 端末の幅を超える行（折り返しをつなぐ）（OSC 133） | × | 入力が一致するブロックが無い |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | － | このシェルのプロンプトでは知らせられない（受け取った値: None） |
| 3000 行の出力（OSC 133） | × | 0 行（最初 ``、最後 ``）、203 ms |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、203 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | ○ | `ping -n 30 127.0.0.1` に Ctrl-C → 約 24 ms で戻った、その後も使える |
| 入力履歴（ブロックの入力の一覧） | × | 1 件: `echo hello` |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 2999、取りこぼし 0 回、写すのにかかった時間の合計 15 ms |

○ 11 / × 6

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
echo hello
hello
echo 日本語テスト
日本語テスト
echo ①★※─ ○
①★※─○
efghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
cmd /c exit 3
exit status 3
cmd /c "for /l %i in (1,1,3000) do @echo %i"
ping -n 30 127.0.0.1
127.0.0.1 に ping を送信しています 32 バイトのデータ:
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 の ping 統計:
    パケット数: 送信 = 2、受信 = 2、損失 = 0 (0% の損失)、
ラウンド トリップの概算時間 (ミリ秒):
    最小 = 0ms、最大 = 0ms、平均 = 0ms
Ctrl+C
exit status 3221225786
echo alive
alive
exit
```

</details>

nyagos（そのまま）...
### nyagos — そのまま（ふだんの設定）

- 起動: `nyagos`
- PTY: OS 同梱（kernel32）
- OSC 133 が無いときの手がかり: プロンプトの最後の行 ``、プロンプトの行数 2

| 項目 | 結果 | 詳細 |
|---|:-:|---|
| 起動して最初のプロンプトが出る | ○ | 約 213 ms、プロンプト `` |
| ASCII の出力（カーソル位置で推定） | ○ | 出力 `hello` |
| OSC 133 の印が画面にある | － | なし |
| 日本語の入力と出力（カーソル位置で推定） | ○ | 出力 `日本語テスト` |
| 曖昧幅の文字の出力（カーソル位置で推定） | ○ | 出力 `①★※─○` |
| 曖昧幅の文字が 1 桁ずつ並ぶ | ○ | ①@0 ★@1 ※@2 ─@3 ○@4 |
| 色（SGR）が端末に残る | － | このシェルでは簡単に色を出せないので省略 |
| 端末の幅を超える行（折り返しをつなぐ）（カーソル位置で推定） | ○ | 出力 `abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij…` |
| 終了コードを受け取る（OSC 133;D） | － | このシェルのプロンプトでは知らせられない（受け取った値: None） |
| 3000 行の出力（カーソル位置で推定） | ○ | 3000 行（最初 `1`、最後 `3000`）、249 ms |
| Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る | ○ | `ping -n 30 127.0.0.1` に Ctrl-C → 約 107 ms で戻った、その後も使える |
| exit でシェルが終わる | ○ |  |
| 確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない） | ○ | 写した行 3012、取りこぼし 0 回、写すのにかかった時間の合計 14 ms |

○ 10 / × 0

<details><summary>画面の全文（数字だけの行は省略）</summary>

```text
Nihongo Yet Another GOing Shell 4.4.20_2-windows-amd64
(c) 2014-2026 NYAOS.ORG <https://nyaos.org/nyagos>
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 

󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  echo hello
hello
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  echo 日本語テスト
日本語テスト
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  echo ①★※─ ○
①★※─○
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  hijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghij
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  cmd /c exit 3
exit status 3
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  cmd /c "for /l %i in (1,1,3000) do @echo %i"
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  ping -n 30 127.0.0.1
127.0.0.1 に ping を送信しています 32 バイトのデータ:
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 からの応答: バイト数 =32 時間 <1ms TTL=128
127.0.0.1 の ping 統計:
    パケット数: 送信 = 2、受信 = 2、損失 = 0 (0% の損失)、
ラウンド トリップの概算時間 (ミリ秒):
    最小 = 0ms、最大 = 0ms、平均 = 0ms
Ctrl+C
exit status 3221225786
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  echo alive
alive
󰍲 me@win  …\syake-editor\spikes\comint-pty   v1.99.1   18:17 
  exit
```

</details>
