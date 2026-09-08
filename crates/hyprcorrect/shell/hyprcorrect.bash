# Source with: source <(hyprcorrect input init bash)
# These bindings belong to Readline, so they work only at a shell prompt.
# Ctrl-X Ctrl-F corrects the word before point; Ctrl-X Ctrl-G the sentence.
[[ $- == *i* ]] || return 0

_hyprcorrect_input() {
    local boundary=$1 original=$READLINE_LINE point=$READLINE_POINT
    local corrected new_point
    # A process substitution keeps NUL framing intact and avoids evaluating
    # text as shell code. Readline owns the line while this widget is running.
    {
        IFS= read -r -d '' new_point &&
        IFS= read -r -d '' corrected || return 1
    } < <(printf '%s\0%s\0' "$point" "$original" |
        command "$_hyprcorrect_binary" input correct --action "$boundary")
    [[ $new_point =~ ^[0-9]+$ ]] || return 1
    [[ $READLINE_LINE == "$original" && $READLINE_POINT == "$point" ]] || return 1
    # READLINE_POINT is bytes, even in a UTF-8 locale.
    local LC_ALL=C
    (( ${#new_point} <= 5 && 10#$new_point <= ${#corrected} && ${#corrected} <= 32768 )) || return 1
    READLINE_LINE=$corrected
    READLINE_POINT=$new_point
}

bind -x '"\C-x\C-f":_hyprcorrect_input word'
bind -x '"\C-x\C-g":_hyprcorrect_input sentence'

# One-chord terminal bindings, also forwarded by the desktop daemon.
bind -x '"\e\C-f":_hyprcorrect_input word'
bind -x '"\e\C-g":_hyprcorrect_input sentence'
bind -x '"\e\C-r":_hyprcorrect_input review'
bind -x '"\e\C-l":_hyprcorrect_input review-llm'
bind -x '"\e[25~":_hyprcorrect_input word'
bind -x '"\e[26~":_hyprcorrect_input sentence'
bind -x '"\e[1;2P":_hyprcorrect_input word'
bind -x '"\e[1;2Q":_hyprcorrect_input sentence'
