-- syake のシェル統合（nyagos。docs/concept-r4.md §5-6、§8 の C12）。
-- ふだんの設定（~/.nyagos、nyagos.d/*.lua）を読んだ後に、`nyagos -k "lua_f このファイル"` で読む。
--
-- OSC 133 の A / B（プロンプトの始まりと終わり）は、プロンプトの文字列に入れると nyagos の行編集が幅に数えて
-- しまい、プロンプトが崩れる。そこで入れずに、syake がプロンプトの形（shell.prompt_regexp）で区切る。
-- ここでは、プロンプトを出す直前に、前のコマンドの終わり（OSC 133;D と終了コード）と、いまのフォルダ（OSC 7）を
-- 直に書く（カーソルを動かさないので、行編集の桁はずれない）。いまのプロンプトの関数（利用者のもの）は包む。
local syake_prompt = nyagos.prompt
local syake_started = false
nyagos.prompt = function(...)
  local out = ""
  if syake_started then
    out = "\27]133;D;" .. tostring(nyagos.env.ERRORLEVEL or 0) .. "\27\\"
  end
  syake_started = true
  local wd = string.gsub(nyagos.getwd(), "\\", "/")
  nyagos.write(out .. "\27]7;file://localhost/" .. wd .. "\27\\")
  return syake_prompt(...)
end
