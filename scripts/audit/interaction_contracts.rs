#[cfg(test)]
mod review_contracts {
    use super::*;
    use puptr_core::lang::Detector;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn language_corpus_measures_recognition_and_checks_foreign_safety() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!(env!("AUDIT_LANGUAGE_CASES"))).unwrap();
        let mut correct = 0;
        let mut dangerous = Vec::new();
        let cases = cases.as_array().unwrap();
        for case in cases {
            let native = case["native"].as_str().unwrap();
            let text = case["text"].as_str().unwrap();
            let expected = case["language"].as_str().unwrap();
            let detector = Detector::new(native).unwrap();
            let assessment = detector.assess(text);
            let detected = assessment
                .language
                .as_ref()
                .map(|lang| lang.code())
                .unwrap_or("unknown");
            correct += usize::from(detected == expected);
            if detected != expected {
                eprintln!(
                    "recognition mismatch: expected={expected}, actual={detected}, text={text:?}"
                );
            }
            if expected != native && assessment.auto_insert {
                dangerous.push(format!("{native}: {text:?} ({detected})"));
            }
            if case["ambiguous"].as_bool() == Some(true) && assessment.auto_insert {
                dangerous.push(format!("ambiguous {native}: {text:?}"));
            }
        }
        // Точную оценку качества печатаем, а не подбираем порог под набор.
        // Контракт здесь — отсутствие опасной подмены чужого текста родным.
        eprintln!(
            "CORPUS: exact language={correct}/{}, dangerous insertion={}",
            cases.len(),
            dangerous.len()
        );
        assert!(dangerous.is_empty(), "{dangerous:?}");
    }

    #[test]
    fn chinese_greeting_is_not_native_korean() {
        let detector = Detector::new("ko").unwrap();
        let language = detector.detect("你好").map(|lang| lang.code().to_string());
        assert_ne!(
            language,
            Some("ko".into()),
            "китайское приветствие не должно запускать автовставку как корейское"
        );
    }

    #[test]
    fn korean_greeting_is_not_native_japanese() {
        let detector = Detector::new("ja").unwrap();
        let language = detector.detect("안녕").map(|lang| lang.code().to_string());
        assert_ne!(
            language,
            Some("ja".into()),
            "хангыль не является японским родным текстом"
        );
    }

    #[test]
    fn russian_yo_is_not_native_ukrainian() {
        let detector = Detector::new("uk").unwrap();
        let language = detector.detect("всё").map(|lang| lang.code().to_string());
        assert_ne!(
            language,
            Some("uk".into()),
            "буквы ё нет в украинском алфавите"
        );
    }

    struct RacePlatform {
        clipboard: Mutex<String>,
        events: Mutex<Vec<&'static str>>,
        current: AtomicBool,
        replace_clipboard: bool,
        change_focus_on_paste: bool,
    }

    impl RacePlatform {
        fn new(replace_clipboard: bool, change_focus_on_paste: bool) -> Self {
            Self {
                clipboard: Mutex::default(),
                events: Mutex::default(),
                current: AtomicBool::new(true),
                replace_clipboard,
                change_focus_on_paste,
            }
        }
    }

    impl Platform for RacePlatform {
        fn selection(&self) -> Option<String> {
            Some(
                if self.current.load(Ordering::SeqCst) {
                    "source"
                } else {
                    "new-selection"
                }
                .into(),
            )
        }
        fn clipboard(&self) -> Option<String> {
            Some(self.clipboard.lock().unwrap().clone())
        }
        fn active_window(&self) -> Option<puptr_platform::WindowIdentity> {
            None
        }
        fn clipboard_set(&self, text: &str) -> Result<()> {
            self.events.lock().unwrap().push("copy");
            *self.clipboard.lock().unwrap() = if self.replace_clipboard {
                "UNRELATED-CLIPBOARD".into()
            } else {
                text.into()
            };
            Ok(())
        }
        fn paste(&self) -> Result<()> {
            self.events.lock().unwrap().push("paste");
            if self.change_focus_on_paste {
                self.current.store(false, Ordering::SeqCst);
            }
            Ok(())
        }
        fn clear_selection(&self) {
            self.events.lock().unwrap().push("clear");
        }
        fn cursor_position(&self) -> Option<(i32, i32)> {
            None
        }
        fn monitor_size(&self) -> Option<(i32, i32)> {
            None
        }
        fn notify(&self, _: &str, _: &str) {}
    }

    #[test]
    fn ordinary_guarded_insert_still_pastes_once() {
        let platform = RacePlatform::new(false, false);
        let result = guarded_insert(&platform, "translation", || {
            platform.current.load(Ordering::SeqCst)
        });
        assert!(result.unwrap());
        let events = platform.events.lock().unwrap();
        assert_eq!(events.iter().filter(|event| **event == "copy").count(), 1);
        assert_eq!(events.iter().filter(|event| **event == "paste").count(), 1);
        assert!(
            events.iter().position(|event| *event == "copy")
                < events.iter().position(|event| *event == "paste")
        );
    }

    #[test]
    fn clipboard_replaced_before_paste_must_not_be_inserted() {
        let platform = RacePlatform::new(true, false);
        let result = guarded_insert(&platform, "translation", || {
            platform.current.load(Ordering::SeqCst)
        });
        let events = platform.events.lock().unwrap();
        eprintln!("clipboard race: result={result:?}, events={events:?}");
        assert!(
            !events.contains(&"paste"),
            "нельзя вставлять посторонний clipboard вместо перевода"
        );
    }

    #[test]
    fn focus_change_during_dispatch_must_not_clear_new_selection() {
        let platform = RacePlatform::new(false, true);
        let _ = guarded_insert(&platform, "translation", || {
            platform.current.load(Ordering::SeqCst)
        });
        let events = platform.events.lock().unwrap();
        eprintln!("focus race: events={events:?}");
        assert!(
            events.contains(&"paste"),
            "сначала действительно пробуем отправить shortcut"
        );
        assert!(
            !events.contains(&"clear"),
            "после смены фокуса нельзя очищать новое выделение"
        );
    }

    #[test]
    fn blocked_clipboard_stdin_has_a_total_deadline() {
        // PATH содержит только тестовый wl-copy, который 5 с не читает
        // stdin. Полмегабайта заведомо не поместятся в pipe целиком.
        let start = std::time::Instant::now();
        let result = Linux::new().clipboard_set(&"x".repeat(512 * 1024));
        let elapsed = start.elapsed();
        eprintln!("blocked stdin elapsed={elapsed:?}, result={result:?}");
        assert!(result.is_err());
        assert!(
            elapsed < Duration::from_secs(3),
            "бюджет локальной операции — 2 с; ожидание stdin заняло {elapsed:?}"
        );
        let pid = std::fs::read_to_string(std::env::var("AUDIT_COPY_PID").unwrap()).unwrap();
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "свой дочерний процесс должен быть завершён и собран"
        );
    }

    #[test]
    fn expired_last_translation_should_not_retain_plaintext() {
        // Предлагаемый privacy-контракт: устаревший runtime-кэш удаляется
        // при обращении. Проверяем только свой временный каталог.
        let private_text = "PRIVATE-TRANSLATION-SENTINEL";
        // Новый API вообще не принимает текст перевода — только token.
        // Sentinel передаём как исходник, чтобы проверить и его хеширование.
        remember_last(
            Some("audit-window"),
            private_text,
            true,
            Some("opaque-token"),
        );
        let path = last_translation_path();
        let mut last: LastTranslation =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        last.at = now_secs().saturating_sub(STALE_SELECTION_SECS + 1);
        std::fs::write(&path, serde_json::to_vec(&last).unwrap()).unwrap();
        assert!(stale_last(private_text, Some("audit-window")).is_none());
        let retained = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            !retained.contains(private_text),
            "восемь секунд прошли, но полный перевод всё ещё лежит в runtime-файле"
        );
    }
}
