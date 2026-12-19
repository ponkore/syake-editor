# syake の comint（M-x shell）のシェル統合: zsh。利用者の .zshrc を読んでから、OSC 133 と OSC 7 を出す
ZDOTDIR=${SYAKE_USER_ZDOTDIR:-$HOME}
[[ -f $ZDOTDIR/.zshrc ]] && source "$ZDOTDIR/.zshrc"

autoload -Uz add-zsh-hook
__syake_ran=
# 終了コードは、ほかの precmd より先に覚える
__syake_status() { __syake_ec=$? }
__syake_precmd() {
  if [[ -n $__syake_ran ]]; then printf '\e]133;D;%d\a' "$__syake_ec"; fi
  __syake_ran=
  printf '\e]7;file://%s%s\a' "$HOST" "${PWD// /%20}"
  # プロンプトを印で囲む（starship などが毎回 PS1 を作り直しても、作り直さなくても二重にならないように）
  if [[ $PS1 != "$__syake_ps1" ]]; then __syake_base=$PS1; fi
  __syake_ps1=$'%{\e]133;A\a%}'"$__syake_base"$'%{\e]133;B\a%}'
  PS1=$__syake_ps1
}
__syake_preexec() { __syake_ran=1; printf '\e]133;C\a' }
precmd_functions=(__syake_status $precmd_functions)
add-zsh-hook precmd __syake_precmd
add-zsh-hook preexec __syake_preexec
