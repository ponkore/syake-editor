# syake-editor comint スパイク: zsh の OSC 133（シェル統合）
# ZDOTDIR をこのディレクトリにして起動する
unsetopt PROMPT_SP
HISTFILE=
__syake_ran=
precmd() {
  local ec=$?
  if [[ -n $__syake_ran ]]; then printf '\e]133;D;%d\a' $ec; fi
  __syake_ran=
}
preexec() { __syake_ran=1; printf '\e]133;C\a' }
PS1=$'%{\e]133;A\a%}zsh %1~ %# %{\e]133;B\a%}'
