//! Подсказки берём из того же источника, что и вкладка хоткеев в TUI.

use puptr_platform::hotkeys::display_combo;
use std::collections::HashMap;

pub fn translation_hint(bindings: &HashMap<String, String>, compose: bool) -> String {
    let assigned = |id| bindings.get(id).filter(|combo| !combo.trim().is_empty());
    let language_action = if compose { "pick_compose" } else { "pick_read" };
    let language = assigned(language_action)
        .map(|combo| format!("{} — язык", display_combo(combo)))
        .unwrap_or_else(|| "Клик по языку — сменить".into());
    let close = assigned("smart")
        .map(|combo| format!("{} — закрыть", display_combo(combo)))
        .unwrap_or_else(|| "Клик по тексту — закрыть".into());
    // Две короткие строки не превращают перевод одного слова в широкую плашку.
    format!("{language}\n{close}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use puptr_platform::hotkeys::from_text;

    #[cfg(unix)]
    #[test]
    fn uses_reassigned_hotkeys_instead_of_defaults() {
        let bindings = from_text(
            "o.bind(\"ALT + code:24\", \"Перевод: умный\", \"cmd\")\n\
            o.bind(\"ALT + code:52\", \"Перевод: язык чтения\", \"cmd\")\n\
            o.bind(\"ALT + code:54\", \"Перевод: язык сочинения\", \"cmd\")\n",
        );
        assert_eq!(
            translation_hint(&bindings, false),
            "Alt+Z — язык\nAlt+Q — закрыть"
        );
        assert_eq!(
            translation_hint(&bindings, true),
            "Alt+C — язык\nAlt+Q — закрыть"
        );
    }

    #[test]
    fn absent_bindings_offer_mouse_actions_not_invented_hotkeys() {
        let hint = translation_hint(&HashMap::new(), false);
        assert!(hint.contains("Клик по языку"));
        assert!(hint.contains("Клик по тексту"));
        assert!(!hint.contains("Alt"));
        assert!(!hint.contains("Ctrl"));
    }
}
