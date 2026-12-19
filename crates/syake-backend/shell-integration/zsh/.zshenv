# syake の comint（M-x shell）のシェル統合: zsh（docs/concept-r4.md §5-6）。
# syake は ZDOTDIR をこのフォルダにして zsh を起動する。利用者の ZDOTDIR（無ければ HOME）は SYAKE_USER_ZDOTDIR で届く。
# 利用者の .zshenv を読み、.zshrc はこのフォルダのもの（利用者の .zshrc を読んでから統合を足す）を使わせる
__syake_zdotdir=$ZDOTDIR
ZDOTDIR=${SYAKE_USER_ZDOTDIR:-$HOME}
[[ -f $ZDOTDIR/.zshenv ]] && source "$ZDOTDIR/.zshenv"
# 利用者の .zshenv が ZDOTDIR を変えていれば、そちらの .zshrc を読む
SYAKE_USER_ZDOTDIR=$ZDOTDIR
ZDOTDIR=$__syake_zdotdir
unset __syake_zdotdir
