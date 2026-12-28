//! Embedded shell startup scripts installed under `<home>/shell/` for
//! interactive default `zsh` and `bash` sessions, and what `fish` is started with.

pub(super) const ZSHENV: &str = r#"# Yori zsh startup shim: restores ZDOTDIR, runs the user .zshenv, and
# installs Yori's shell integration once .zshrc and .zlogin have finished.
if [[ -n ${YORI_ORIG_ZDOTDIR+x} ]]; then
  builtin export ZDOTDIR=$YORI_ORIG_ZDOTDIR
  builtin unset YORI_ORIG_ZDOTDIR
else
  builtin unset ZDOTDIR
fi

{
  builtin typeset _yori_user_zshenv="${ZDOTDIR:-$HOME}/.zshenv"
  [[ -r $_yori_user_zshenv ]] && builtin source -- "$_yori_user_zshenv"
} always {
  builtin unset _yori_user_zshenv
  if [[ -o interactive ]]; then
    builtin typeset -g _yori_shell_dir="${${(%):-%x}:A:h}"
    builtin typeset -ga precmd_functions
    _yori_programs_first() {
      emulate -L zsh
      [[ -n ${YORI_PROGRAMS-} ]] && path=("$YORI_PROGRAMS" ${path:#"$YORI_PROGRAMS"})
    }
    _yori_shell_init() {
      precmd_functions=(${precmd_functions:#_yori_shell_init})
      builtin unfunction -- _yori_shell_init 2>/dev/null
      builtin typeset _yori_dir="$_yori_shell_dir"
      builtin unset _yori_shell_dir
      _yori_programs_first
      builtin unfunction -- _yori_programs_first
      [[ -r "$_yori_dir/shift-select.zsh" ]] && builtin source -- "$_yori_dir/shift-select.zsh"
      [[ -r "$_yori_dir/prompt-marks.zsh" ]] && builtin source -- "$_yori_dir/prompt-marks.zsh"
    }
    precmd_functions+=(_yori_shell_init)
  fi
}
"#;

pub(super) const ZSH_PROMPT_MARKS: &str = r#"# OSC 133 semantic prompt marks for zsh (A: prompt start, B: input start,
# C: command start, D: command finished). Skips PS1 wrapping if the user's
# prompt already emits OSC 133.
[[ -n ${_yori_osc133_loaded-} ]] && return 0
builtin typeset -g _yori_osc133_loaded=1
builtin typeset -g _yori_osc133_cmd_ran=0

_yori_osc133_preexec() {
  _yori_osc133_cmd_ran=1
  builtin printf '\033]133;C\007'
}

_yori_osc133_precmd() {
  builtin local _yori_status=$?
  if (( _yori_osc133_cmd_ran )); then
    _yori_osc133_cmd_ran=0
    builtin printf '\033]133;D;%d\007' "$_yori_status"
  fi
  if [[ ${PS1-} != *$'\e]133;'* ]]; then
    PS1="%{"$'\e]133;A\a'"%}${PS1-}%{"$'\e]133;B\a'"%}"
  fi
}

builtin typeset -ga precmd_functions preexec_functions
precmd_functions+=(_yori_osc133_precmd)
preexec_functions+=(_yori_osc133_preexec)
_yori_osc133_precmd
"#;

pub(super) const BASH_INIT: &str = r#"# Yori bash startup shim: sources the user's login profile, then installs
# OSC 133 semantic prompt marks (A/B/C/D) without overriding user prompts.
[[ -r /etc/profile ]] && source /etc/profile
if [[ -r "$HOME/.bash_profile" ]]; then
  source "$HOME/.bash_profile"
elif [[ -r "$HOME/.bash_login" ]]; then
  source "$HOME/.bash_login"
elif [[ -r "$HOME/.profile" ]]; then
  source "$HOME/.profile"
elif [[ -r "$HOME/.bashrc" ]]; then
  source "$HOME/.bashrc"
fi

if [[ -n "${YORI_PROGRAMS-}" ]]; then
  PATH=":$PATH:"
  while [[ "$PATH" == *":$YORI_PROGRAMS:"* ]]; do
    PATH="${PATH//":$YORI_PROGRAMS:"/:}"
  done
  PATH="${PATH#:}"
  PATH="${PATH%:}"
  export PATH="$YORI_PROGRAMS${PATH:+:$PATH}"
fi

if [[ -z "${_yori_osc133_loaded-}" ]]; then
  _yori_osc133_loaded=1
  _yori_osc133_seen=0

  _yori_osc133_precmd() {
    local _yori_status=$?
    if (( _yori_osc133_seen )); then
      printf '\033]133;D;%d\007' "$_yori_status"
    else
      _yori_osc133_seen=1
    fi
    if [[ "${PS1-}" != *$'\033]133;'* ]]; then
      PS1="\[\033]133;A\007\]${PS1-}\[\033]133;B\007\]"
    fi
    return "$_yori_status"
  }

  if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    if [[ "${PS0-}" != *$'\033]133;'* ]]; then
      PS0="${PS0-}"$'\033]133;C\007'
    fi
  fi

  if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND+=(_yori_osc133_precmd)
  elif [[ -n "${PROMPT_COMMAND-}" ]]; then
    PROMPT_COMMAND="${PROMPT_COMMAND%;};_yori_osc133_precmd"
  else
    PROMPT_COMMAND="_yori_osc133_precmd"
  fi
fi
"#;

/// Passed to fish as `--init-command`, which it runs after its configuration.
pub(super) const FISH_INIT: &str =
    "set -q YORI_PROGRAMS; and set -gx PATH $YORI_PROGRAMS (string match -e -v -- $YORI_PROGRAMS $PATH)";

pub(super) const SHIFT_SELECT: &str = r#"# Shift+Arrow / Shift+Option+Arrow text selection for zsh emacs mode.
[[ $(builtin bindkey -lL main 2>/dev/null) == *emacs* ]] || return 0
builtin bindkey -l shiftselect >/dev/null 2>&1 && return 0

_yori_shift_move() {
  emulate -L zsh
  if (( !REGION_ACTIVE )); then
    zle set-mark-command
    zle -K shiftselect
  fi
  zle "${WIDGET#_yori_shift_}"
  if (( MARK == CURSOR )); then
    REGION_ACTIVE=0
    zle -K main
  fi
}

_yori_shift_delete() {
  emulate -L zsh
  if (( MARK == CURSOR )); then
    REGION_ACTIVE=0
    zle -K main
    zle -U -- "$KEYS"
  else
    zle kill-region -w
    zle -K main
  fi
}

_yori_shift_replace() {
  emulate -L zsh
  zle kill-region -w
  zle -K main
  zle -U -- "$KEYS"
}

_yori_shift_deselect() {
  emulate -L zsh
  REGION_ACTIVE=0
  zle -K main
  zle -U -- "$KEYS"
}

_yori_shift_cancel() {
  emulate -L zsh
  REGION_ACTIVE=0
  zle -K main
}

_yori_shift_paste() {
  emulate -L zsh
  zle kill-region -w
  zle -K main
  zle bracketed-paste
}

builtin bindkey -N shiftselect
builtin bindkey -M shiftselect -R "^@"-"^Z" _yori_shift_deselect
builtin bindkey -M shiftselect -R "^\\"-"^_" _yori_shift_deselect
builtin bindkey -M shiftselect -R " "-"~" _yori_shift_replace
builtin bindkey -M shiftselect -R "\M-^@"-"\M-^?" _yori_shift_replace
builtin bindkey -M shiftselect "^?" _yori_shift_delete
builtin bindkey -M shiftselect "^H" _yori_shift_delete
builtin bindkey -M shiftselect "\e[3~" _yori_shift_delete
builtin bindkey -M shiftselect "\e^?" _yori_shift_delete
builtin bindkey -M shiftselect "\e^H" _yori_shift_delete
builtin bindkey -M shiftselect "\ed" _yori_shift_delete
builtin bindkey -M shiftselect "\e[3;3~" _yori_shift_delete
builtin bindkey -M shiftselect "\e[200~" _yori_shift_paste
builtin bindkey -M shiftselect "^[" _yori_shift_cancel
builtin bindkey -M shiftselect "^G" _yori_shift_cancel
for _yori_k in "\e[D" "\e[C" "\e[A" "\e[B" "\eOD" "\eOC" "\eOA" "\eOB" "\eb" "\ef" "\e[H" "\e[F" "\eOH" "\eOF"; do
  builtin bindkey -M shiftselect "$_yori_k" _yori_shift_deselect
done

zle -N _yori_shift_delete
zle -N _yori_shift_replace
zle -N _yori_shift_deselect
zle -N _yori_shift_cancel
zle -N _yori_shift_paste

builtin typeset -a _yori_shift_keys
_yori_shift_keys=(
  "\e[1;2D" backward-char
  "\e[1;2C" forward-char
  "\e[1;2A" up-line
  "\e[1;2B" down-line
  "\e[1;4D" backward-word
  "\e[1;4C" forward-word
  "\e[1;6D" backward-word
  "\e[1;6C" forward-word
  "\e[1;2H" beginning-of-line
  "\e[1;2F" end-of-line
)
builtin typeset _yori_seq _yori_target
for _yori_seq _yori_target in "${_yori_shift_keys[@]}"; do
  zle -N "_yori_shift_${_yori_target}" _yori_shift_move
  builtin bindkey -M shiftselect "$_yori_seq" "_yori_shift_${_yori_target}"
  if [[ $(builtin bindkey -M emacs "$_yori_seq" 2>/dev/null) == *"undefined-key"* ]]; then
    builtin bindkey -M emacs "$_yori_seq" "_yori_shift_${_yori_target}"
  fi
done
builtin unset _yori_k _yori_seq _yori_target _yori_shift_keys
"#;
