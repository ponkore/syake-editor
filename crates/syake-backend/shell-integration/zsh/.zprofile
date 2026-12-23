# syake のシェル統合: zsh のログインシェル（M-x vterm で "zsh -l" としたとき）。利用者の .zprofile を読む
__syake_zdotdir=$ZDOTDIR
ZDOTDIR=${SYAKE_USER_ZDOTDIR:-$HOME}
[[ -f $ZDOTDIR/.zprofile ]] && source "$ZDOTDIR/.zprofile"
ZDOTDIR=$__syake_zdotdir
unset __syake_zdotdir
