# Shared Bash/Zsh launch integration (Linux). Only installation writes launchers.
[[ $- == *i* ]] || return 0
export HYPRCORRECT_LAUNCHER_DIR=$_hyprcorrect_launcher_dir
if [[ -d $_hyprcorrect_launcher_dir ]]; then
    # Put the executable launchers first for children and multiplexer servers,
    # removing old copies so repeated sourcing does not grow PATH.
    _hyprcorrect_path_tail=$PATH
    _hyprcorrect_path_new=$_hyprcorrect_launcher_dir
    while [[ $_hyprcorrect_path_tail == *:* ]]; do
        _hyprcorrect_path_part=${_hyprcorrect_path_tail%%:*}
        _hyprcorrect_path_tail=${_hyprcorrect_path_tail#*:}
        if [[ $_hyprcorrect_path_part != "$_hyprcorrect_launcher_dir" ]]; then
            _hyprcorrect_path_new+=:$_hyprcorrect_path_part
        fi
    done
    if [[ $_hyprcorrect_path_tail != "$_hyprcorrect_launcher_dir" ]]; then
        _hyprcorrect_path_new+=:$_hyprcorrect_path_tail
    fi
    export PATH=$_hyprcorrect_path_new
    unset _hyprcorrect_path_tail _hyprcorrect_path_new _hyprcorrect_path_part
fi

_hyprcorrect_agent() {
    local app=$1
    shift
    command "$_hyprcorrect_binary" input agent --auto "$app" -- "$@"
}
_hyprcorrect_tui() { command "$_hyprcorrect_binary" input run --auto -- "$@"; }
htui() { command "$_hyprcorrect_binary" input run "$@"; }
# Retain this forwarding helper for already-loaded versions of our codex function.
_hyprcorrect_codex() { _hyprcorrect_agent codex "$@"; }
hcodex() { _hyprcorrect_agent codex "$@"; }
hclaude() { _hyprcorrect_agent claude "$@"; }
hkimi() { _hyprcorrect_agent kimi "$@"; }

# Native `input init` appends profile-derived forwarding functions. Existing
# aliases/functions and completion keep precedence; PATH covers child shells.
