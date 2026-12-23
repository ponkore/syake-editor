# syake のシェル統合: zsh のログインシェル。ふつうは、.zshrc が ZDOTDIR を戻すので、利用者の .zlogin が直に読まれる
[[ -f ${SYAKE_USER_ZDOTDIR:-$HOME}/.zlogin ]] && source "${SYAKE_USER_ZDOTDIR:-$HOME}/.zlogin"
