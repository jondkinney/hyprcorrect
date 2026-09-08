//! Review an editor-owned range without sharing the daemon's review file.

use hyprcorrect_core::input::{Action, MAX_TARGET_BYTES, Target};
use hyprcorrect_core::runtime::ReviewRequest;
use hyprcorrect_core::{Config, OfflineProvider, ProviderId};

pub fn review(target: &Target, action: Action, config: Config) -> Result<Option<String>, String> {
    let spell = OfflineProvider::en_us().map_err(|e| e.to_string())?;
    let llm = super::build_llm(&config);
    let lt = super::build_languagetool(&config);
    let (screen_width, screen_height) = super::focused_monitor_size();
    let request = ReviewRequest {
        original: target.original().into(),
        corrected: target.original().into(),
        trailing: String::new(),
        chars_before_caret: 0,
        chars_after_caret: 0,
        window_address: String::new(),
        suggestions: Vec::new(),
        pending: true,
        screen_width,
        screen_height,
        llm_available: llm.is_some(),
        from_llm: false,
    };
    let initial = request.clone();
    hyprcorrect_ui::run_input_review(initial, move |escalate| {
        let selected = if escalate || action == Action::ReviewLlm {
            ProviderId::Llm
        } else {
            config.providers.smart
        };
        let (mut corrected, used, mut suggestions) = super::correct_sentence_with_suggestions(
            &request.original,
            selected,
            llm.as_ref(),
            lt.as_ref(),
            &spell,
            config.behavior.fallback_to_languagetool,
        );
        if corrected.len() > MAX_TARGET_BYTES
            || !super::is_plausible_correction(&request.original, &corrected)
            || corrected
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            corrected.clone_from(&request.original);
            suggestions.clear();
        }
        // Bound the per-field alternatives before the UI retains them.
        suggestions.truncate(256);
        suggestions.retain(|set| set.word.len() <= 256);
        for set in &mut suggestions {
            set.options.truncate(16);
            set.options
                .retain(|word| word.len() <= 256 && !word.chars().any(char::is_control));
        }
        ReviewRequest {
            corrected,
            suggestions,
            from_llm: used == ProviderId::Llm,
            pending: false,
            ..request.clone()
        }
    })
}
