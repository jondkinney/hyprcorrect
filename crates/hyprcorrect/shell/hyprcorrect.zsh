# Source with: source <(hyprcorrect input init zsh)
# Ctrl-X Ctrl-F corrects the word before point; Ctrl-X Ctrl-G the sentence.
[[ -o interactive ]] || return 0

_hyprcorrect_input() {
    emulate -L zsh
    local boundary=$1 original=$BUFFER point=$CURSOR
    local corrected new_point
    {
        IFS= read -r -d '' new_point &&
        IFS= read -r -d '' corrected || return 1
    } < <(printf '%s\0%s\0' "$point" "$original" |
        command "$_hyprcorrect_binary" input correct --action "$boundary" --character-cursor)
    [[ $new_point == <-> && ${#new_point} -le 5 ]] || return 1
    [[ $BUFFER == "$original" && $CURSOR == "$point" ]] || return 1
    (( new_point <= ${#corrected} )) || return 1
    BUFFER=$corrected
    CURSOR=$new_point
}

_hyprcorrect_word() { _hyprcorrect_input word }
_hyprcorrect_sentence() { _hyprcorrect_input sentence }
_hyprcorrect_review() { _hyprcorrect_input review }
_hyprcorrect_review_llm() { _hyprcorrect_input review-llm }
zle -N _hyprcorrect_word
zle -N _hyprcorrect_sentence
zle -N _hyprcorrect_review
zle -N _hyprcorrect_review_llm
bindkey '^X^F' _hyprcorrect_word
bindkey '^X^G' _hyprcorrect_sentence
bindkey '^[^F' _hyprcorrect_word
bindkey '^[^G' _hyprcorrect_sentence
bindkey '^[^R' _hyprcorrect_review
bindkey '^[^L' _hyprcorrect_review_llm
bindkey '^[[25~' _hyprcorrect_word
bindkey '^[[26~' _hyprcorrect_sentence
bindkey '^[[1;2P' _hyprcorrect_word
bindkey '^[[1;2Q' _hyprcorrect_sentence
