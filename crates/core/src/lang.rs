//! Определение языка текста.
//!
//! Зачем это вообще нужно: чтобы «умный» хоткей сам понимал направление
//! перевода. Текст на родном языке (обычно русский) — переводим на язык
//! сочинения и вставляем в строку. Чужой текст — переводим на язык чтения
//! и показываем облачком. Именно поэтому в облачке так важно корректно
//! опознать **незнакомый** язык.
//!
//! Детектор работает поверх компактных языковых пакетов (`.lp`) из модуля
//! [`crate::langpacks`]: правила алфавитов и характерных букв + вероятностная
//! модель символьных 1..5-грамм (в духе `lingua`), но без вшивания сотен МБ
//! данных в бинарник.

use std::fmt;

#[cfg(feature = "detect")]
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[cfg(feature = "detect")]
use crate::langpacks::{self, LangPack};

/// Языковой код в формате ISO 639-1 (`"ru"`, `"en"`, …) либо `"auto"`.
///
/// Отдельный тип, а не голая строка, чтобы код языка нельзя было случайно
/// перепутать с текстом перевода.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Debug)]
#[serde(transparent)]
pub struct Lang(String);

impl Lang {
    /// Создать язык из кода (`"RU"` → `"ru"`).
    pub fn new(code: impl Into<String>) -> Self {
        Self(code.into().to_lowercase())
    }

    /// «Определить автоматически» — используется как язык-источник.
    pub fn auto() -> Self {
        Self::new("auto")
    }

    /// Код языка.
    pub fn code(&self) -> &str {
        &self.0
    }

    /// Это «auto»?
    pub fn is_auto(&self) -> bool {
        self.0 == "auto"
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Полная карточка поддерживаемого языка (для интерфейса и умного поиска).
#[derive(Copy, Clone, Debug)]
pub struct LanguageInfo {
    pub code: &'static str,
    pub native_name: &'static str,
    pub name_ru: &'static str,
    pub name_en: &'static str,
    pub name_uk: &'static str,
    /// Дополнительные поисковые синонимы (например, «фарси», «голландский»).
    pub aliases: &'static str,
}

/// Каталог всех 63 поддерживаемых языков: код ISO 639-1, самоназвание и
/// локализованные названия для поиска на русском, английском и украинском.
///
/// Вынесен без привязки к моделям, чтобы `puptr-popup`, `puptr-tui` и
/// `puptr-gui` могли читать список языков без загрузки n-граммных таблиц.
const LANGUAGE_CATALOG: &[LanguageInfo] = &[
    // Базовые и популярные языки (10 из них входят в DEFAULT_ENABLED).
    LanguageInfo {
        code: "en",
        native_name: "English",
        name_ru: "Английский",
        name_en: "English",
        name_uk: "Англійська",
        aliases: "usa uk britain америк британ",
    },
    LanguageInfo {
        code: "de",
        native_name: "Deutsch",
        name_ru: "Немецкий",
        name_en: "German",
        name_uk: "Німецька",
        aliases: "герман австрия швейцария",
    },
    LanguageInfo {
        code: "it",
        native_name: "Italiano",
        name_ru: "Итальянский",
        name_en: "Italian",
        name_uk: "Італійська",
        aliases: "италия",
    },
    LanguageInfo {
        code: "fr",
        native_name: "Français",
        name_ru: "Французский",
        name_en: "French",
        name_uk: "Французька",
        aliases: "франция канада français canadien",
    },
    LanguageInfo {
        code: "pl",
        native_name: "Polski",
        name_ru: "Польский",
        name_en: "Polish",
        name_uk: "Польська",
        aliases: "польша",
    },
    LanguageInfo {
        code: "pt",
        native_name: "Português",
        name_ru: "Португальский",
        name_en: "Portuguese",
        name_uk: "Португальська",
        aliases: "португалия бразилия brazil",
    },
    LanguageInfo {
        code: "es",
        native_name: "Español",
        name_ru: "Испанский",
        name_en: "Spanish",
        name_uk: "Іспанська",
        aliases: "испания мексика латинская",
    },
    LanguageInfo {
        code: "uk",
        native_name: "Українська",
        name_ru: "Украинский",
        name_en: "Ukrainian",
        name_uk: "Українська",
        aliases: "украина",
    },
    LanguageInfo {
        code: "ru",
        native_name: "Русский",
        name_ru: "Русский",
        name_en: "Russian",
        name_uk: "Російська",
        aliases: "россия",
    },
    LanguageInfo {
        code: "ko",
        native_name: "한국어",
        name_ru: "Корейский",
        name_en: "Korean",
        name_uk: "Корейська",
        aliases: "корея hangul хангыль",
    },
    LanguageInfo {
        code: "vi",
        native_name: "Tiếng Việt",
        name_ru: "Вьетнамский",
        name_en: "Vietnamese",
        name_uk: "В'єтнамська",
        aliases: "вьетнам",
    },
    // Остальные языки мира (устанавливаются по запросу).
    LanguageInfo {
        code: "be",
        native_name: "Беларуская",
        name_ru: "Белорусский",
        name_en: "Belarusian",
        name_uk: "Білоруська",
        aliases: "беларусь беларуский",
    },
    LanguageInfo {
        code: "nl",
        native_name: "Nederlands",
        name_ru: "Нидерландский",
        name_en: "Dutch",
        name_uk: "Нідерландська",
        aliases: "голландский голландия нидерланды holland",
    },
    LanguageInfo {
        code: "cs",
        native_name: "Čeština",
        name_ru: "Чешский",
        name_en: "Czech",
        name_uk: "Чеська",
        aliases: "чехия",
    },
    LanguageInfo {
        code: "tr",
        native_name: "Türkçe",
        name_ru: "Турецкий",
        name_en: "Turkish",
        name_uk: "Турецька",
        aliases: "турция",
    },
    LanguageInfo {
        code: "ar",
        native_name: "العربية",
        name_ru: "Арабский",
        name_en: "Arabic",
        name_uk: "Арабська",
        aliases: "аравия египет оаэ",
    },
    LanguageInfo {
        code: "he",
        native_name: "עברית",
        name_ru: "Иврит",
        name_en: "Hebrew",
        name_uk: "Іврит",
        aliases: "израиль еврейский",
    },
    LanguageInfo {
        code: "zh",
        native_name: "中文",
        name_ru: "Китайский",
        name_en: "Chinese",
        name_uk: "Китайська",
        aliases: "китай мандарин mandarin hanzi",
    },
    LanguageInfo {
        code: "ja",
        native_name: "日本語",
        name_ru: "Японский",
        name_en: "Japanese",
        name_uk: "Японська",
        aliases: "япония kanji кандзи хирагана катакана",
    },
    LanguageInfo {
        code: "el",
        native_name: "Ελληνικά",
        name_ru: "Греческий",
        name_en: "Greek",
        name_uk: "Грецька",
        aliases: "греция кипр",
    },
    LanguageInfo {
        code: "hi",
        native_name: "हिन्दी",
        name_ru: "Хинди",
        name_en: "Hindi",
        name_uk: "Гінді",
        aliases: "индия индийский devanagari",
    },
    LanguageInfo {
        code: "bg",
        native_name: "Български",
        name_ru: "Болгарский",
        name_en: "Bulgarian",
        name_uk: "Болгарська",
        aliases: "болгария",
    },
    LanguageInfo {
        code: "sr",
        native_name: "Српски",
        name_ru: "Сербский",
        name_en: "Serbian",
        name_uk: "Сербська",
        aliases: "сербия",
    },
    LanguageInfo {
        code: "hr",
        native_name: "Hrvatski",
        name_ru: "Хорватский",
        name_en: "Croatian",
        name_uk: "Хорватська",
        aliases: "хорватия",
    },
    LanguageInfo {
        code: "bs",
        native_name: "Bosanski",
        name_ru: "Боснийский",
        name_en: "Bosnian",
        name_uk: "Боснійська",
        aliases: "босния",
    },
    LanguageInfo {
        code: "mk",
        native_name: "Македонски",
        name_ru: "Македонский",
        name_en: "Macedonian",
        name_uk: "Македонська",
        aliases: "македония",
    },
    LanguageInfo {
        code: "sl",
        native_name: "Slovenščina",
        name_ru: "Словенский",
        name_en: "Slovenian",
        name_uk: "Словенська",
        aliases: "словения slovene",
    },
    LanguageInfo {
        code: "sk",
        native_name: "Slovenčina",
        name_ru: "Словацкий",
        name_en: "Slovak",
        name_uk: "Словацька",
        aliases: "словакия",
    },
    LanguageInfo {
        code: "kk",
        native_name: "Қазақша",
        name_ru: "Казахский",
        name_en: "Kazakh",
        name_uk: "Казахська",
        aliases: "казахстан",
    },
    LanguageInfo {
        code: "az",
        native_name: "Azərbaycan",
        name_ru: "Азербайджанский",
        name_en: "Azerbaijani",
        name_uk: "Азербайджанська",
        aliases: "азербайджан",
    },
    LanguageInfo {
        code: "ka",
        native_name: "ქართული",
        name_ru: "Грузинский",
        name_en: "Georgian",
        name_uk: "Грузинська",
        aliases: "грузия kartuli",
    },
    LanguageInfo {
        code: "hy",
        native_name: "Հայերեն",
        name_ru: "Армянский",
        name_en: "Armenian",
        name_uk: "Вірменська",
        aliases: "армения",
    },
    LanguageInfo {
        code: "lt",
        native_name: "Lietuvių",
        name_ru: "Литовский",
        name_en: "Lithuanian",
        name_uk: "Литовська",
        aliases: "литва",
    },
    LanguageInfo {
        code: "lv",
        native_name: "Latviešu",
        name_ru: "Латышский",
        name_en: "Latvian",
        name_uk: "Латиська",
        aliases: "латвия",
    },
    LanguageInfo {
        code: "et",
        native_name: "Eesti",
        name_ru: "Эстонский",
        name_en: "Estonian",
        name_uk: "Естонська",
        aliases: "эстония",
    },
    LanguageInfo {
        code: "ro",
        native_name: "Română",
        name_ru: "Румынский",
        name_en: "Romanian",
        name_uk: "Румунська",
        aliases: "румыния молдавский молдова",
    },
    LanguageInfo {
        code: "hu",
        native_name: "Magyar",
        name_ru: "Венгерский",
        name_en: "Hungarian",
        name_uk: "Угорська",
        aliases: "венгрия мадьярский",
    },
    LanguageInfo {
        code: "sq",
        native_name: "Shqip",
        name_ru: "Албанский",
        name_en: "Albanian",
        name_uk: "Албанська",
        aliases: "албания",
    },
    LanguageInfo {
        code: "mn",
        native_name: "Монгол",
        name_ru: "Монгольский",
        name_en: "Mongolian",
        name_uk: "Монгольська",
        aliases: "монголия",
    },
    LanguageInfo {
        code: "sv",
        native_name: "Svenska",
        name_ru: "Шведский",
        name_en: "Swedish",
        name_uk: "Шведська",
        aliases: "швеция",
    },
    LanguageInfo {
        code: "da",
        native_name: "Dansk",
        name_ru: "Датский",
        name_en: "Danish",
        name_uk: "Данська",
        aliases: "дания",
    },
    LanguageInfo {
        code: "nb",
        native_name: "Norsk",
        name_ru: "Норвежский",
        name_en: "Norwegian",
        name_uk: "Норвезька",
        aliases: "норвегия bokmal букмол",
    },
    LanguageInfo {
        code: "fi",
        native_name: "Suomi",
        name_ru: "Финский",
        name_en: "Finnish",
        name_uk: "Фінська",
        aliases: "финляндия",
    },
    LanguageInfo {
        code: "is",
        native_name: "Íslenska",
        name_ru: "Исландский",
        name_en: "Icelandic",
        name_uk: "Ісландська",
        aliases: "исландия",
    },
    LanguageInfo {
        code: "ca",
        native_name: "Català",
        name_ru: "Каталанский",
        name_en: "Catalan",
        name_uk: "Каталонська",
        aliases: "каталония барселона каталонский",
    },
    LanguageInfo {
        code: "eu",
        native_name: "Euskara",
        name_ru: "Баскский",
        name_en: "Basque",
        name_uk: "Баскська",
        aliases: "страна басков",
    },
    LanguageInfo {
        code: "ga",
        native_name: "Gaeilge",
        name_ru: "Ирландский",
        name_en: "Irish",
        name_uk: "Ірландська",
        aliases: "ирландия гэльский",
    },
    LanguageInfo {
        code: "cy",
        native_name: "Cymraeg",
        name_ru: "Валлийский",
        name_en: "Welsh",
        name_uk: "Валлійська",
        aliases: "уэльс wales",
    },
    LanguageInfo {
        code: "af",
        native_name: "Afrikaans",
        name_ru: "Африкаанс",
        name_en: "Afrikaans",
        name_uk: "Африкаанс",
        aliases: "юар",
    },
    LanguageInfo {
        code: "eo",
        native_name: "Esperanto",
        name_ru: "Эсперанто",
        name_en: "Esperanto",
        name_uk: "Есперанто",
        aliases: "",
    },
    LanguageInfo {
        code: "fa",
        native_name: "فارسی",
        name_ru: "Персидский",
        name_en: "Persian",
        name_uk: "Перська",
        aliases: "фарси иран farsi",
    },
    LanguageInfo {
        code: "ur",
        native_name: "اردو",
        name_ru: "Урду",
        name_en: "Urdu",
        name_uk: "Урду",
        aliases: "пакистан",
    },
    LanguageInfo {
        code: "th",
        native_name: "ไทย",
        name_ru: "Тайский",
        name_en: "Thai",
        name_uk: "Тайська",
        aliases: "таиланд тайланд",
    },
    LanguageInfo {
        code: "id",
        native_name: "Bahasa Indonesia",
        name_ru: "Индонезийский",
        name_en: "Indonesian",
        name_uk: "Індонезійська",
        aliases: "индонезия бали",
    },
    LanguageInfo {
        code: "ms",
        native_name: "Bahasa Melayu",
        name_ru: "Малайский",
        name_en: "Malay",
        name_uk: "Малайська",
        aliases: "малайзия",
    },
    LanguageInfo {
        code: "tl",
        native_name: "Tagalog",
        name_ru: "Филиппинский",
        name_en: "Filipino (Tagalog)",
        name_uk: "Філіппінська",
        aliases: "тагальский филиппины filipino",
    },
    LanguageInfo {
        code: "bn",
        native_name: "বাংলা",
        name_ru: "Бенгальский",
        name_en: "Bengali",
        name_uk: "Бенгальська",
        aliases: "бангладеш",
    },
    LanguageInfo {
        code: "ta",
        native_name: "தமிழ்",
        name_ru: "Тамильский",
        name_en: "Tamil",
        name_uk: "Тамільська",
        aliases: "шри ланка индия",
    },
    LanguageInfo {
        code: "te",
        native_name: "తెలుగు",
        name_ru: "Телугу",
        name_en: "Telugu",
        name_uk: "Телугу",
        aliases: "индия",
    },
    LanguageInfo {
        code: "pa",
        native_name: "ਪੰਜਾਬੀ",
        name_ru: "Панджаби",
        name_en: "Punjabi",
        name_uk: "Панджабі",
        aliases: "пенджабский панджабский индия",
    },
    LanguageInfo {
        code: "gu",
        native_name: "ગુજરાતી",
        name_ru: "Гуджарати",
        name_en: "Gujarati",
        name_uk: "Гуджараті",
        aliases: "индия",
    },
    LanguageInfo {
        code: "mr",
        native_name: "मराठी",
        name_ru: "Маратхи",
        name_en: "Marathi",
        name_uk: "Маратхі",
        aliases: "индия",
    },
    LanguageInfo {
        code: "sw",
        native_name: "Kiswahili",
        name_ru: "Суахили",
        name_en: "Swahili",
        name_uk: "Суахілі",
        aliases: "кения танзания африка",
    },
];

/// Языки, включённые по умолчанию.
///
/// Украинский (`uk`) остаётся встроенным в бинарник (включается в 1 клик в Настройках),
/// но не активирован по умолчанию, чтобы для русскоязычных пользователей короткие
/// кириллические фразы без `ё/ы/э/ъ` не конфликтовали с `uk`.
pub const DEFAULT_ENABLED: &[&str] = &["en", "de", "it", "fr", "pl", "pt", "es", "ru", "ko", "vi"];

/// Полный каталог поддерживаемых языков с локализованными названиями и синонимами.
pub fn language_catalog() -> &'static [LanguageInfo] {
    LANGUAGE_CATALOG
}

/// Список поддерживаемых языков для интерфейса: (код, самоназвание).
pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    LANGUAGE_CATALOG
        .iter()
        .map(|info| (info.code, info.native_name))
}

/// Только включённые языки — для списков интерфейса.
pub fn enabled_languages(
    enabled: &[String],
) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    LANGUAGE_CATALOG.iter().filter_map(move |info| {
        enabled
            .iter()
            .any(|candidate| candidate == info.code)
            .then_some((info.code, info.native_name))
    })
}

/// Определитель языка.
///
/// Потокобезопасен: один экземпляр можно держать в демоне и дёргать из
/// нескольких задач.
#[cfg(feature = "detect")]
pub struct Detector {
    active: Vec<&'static str>,
    packs: HashMap<&'static str, LangPack>,
    native: &'static str,
}

/// Лучшая оценка языка не равна разрешению заменить текст в приложении.
#[cfg(feature = "detect")]
pub struct Assessment {
    pub language: Option<Lang>,
    pub confident: bool,
    pub compose: bool,
    pub auto_insert: bool,
}

#[cfg(feature = "detect")]
impl Detector {
    /// Создать определитель. `native` — код родного языка пользователя
    /// (например, `"ru"`). Возвращает `None`, если язык не поддерживается.
    pub fn new(native: &str) -> Option<Self> {
        let all: Vec<String> = LANGUAGE_CATALOG
            .iter()
            .map(|info| info.code.to_string())
            .collect();
        Self::with_languages(native, &all)
    }

    /// Определитель только по включённым языкам, для которых доступны пакеты.
    ///
    /// Меньше языков — меньше путаницы при определении и быстрее работа.
    /// Родной язык обязан быть включён.
    pub fn with_languages(native: &str, enabled: &[String]) -> Option<Self> {
        let native_code = LANGUAGE_CATALOG
            .iter()
            .find(|info| info.code == native)?
            .code;
        let mut active: Vec<&'static str> = Vec::new();
        let mut packs: HashMap<&'static str, LangPack> = HashMap::new();

        for info in LANGUAGE_CATALOG {
            let code = info.code;
            let requested =
                code == native_code || enabled.iter().any(|candidate| candidate == code);
            if !requested {
                continue;
            }
            if let Some(pack) = langpacks::load_pack(code) {
                active.push(code);
                packs.insert(code, pack);
            } else if code == native_code {
                // Родной язык остаётся активным для правил алфавита даже без файла пакета.
                active.push(code);
            }
        }

        Some(Self {
            active,
            packs,
            native: native_code,
        })
    }

    /// Определить язык текста. `None`, если текст пуст или язык неясен.
    pub fn detect(&self, text: &str) -> Option<Lang> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let values = self.compute_confidence_values(text);
        let best = values.first()?;
        if best.1 <= 0.0 {
            return None;
        }
        let second = values.get(1).map(|(_, v)| *v).unwrap_or(0.0);
        if values.len() >= 2 && (best.1 - second).abs() < f64::EPSILON {
            return None;
        }
        Some(Lang::new(best.0))
    }

    pub fn assess(&self, text: &str) -> Assessment {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Assessment {
                language: None,
                confident: false,
                compose: false,
                auto_insert: false,
            };
        }
        let values = self.compute_confidence_values(trimmed);
        let best = values.first().map(|(_, value)| *value).unwrap_or(0.0);
        let second = values.get(1).map(|(_, value)| *value).unwrap_or(0.0);
        let is_tie = values.len() >= 2 && (best - second).abs() < f64::EPSILON;
        let language = if is_tie || best <= 0.0 {
            None
        } else {
            values.first().map(|(code, _)| Lang::new(*code))
        };
        let native_value = values
            .iter()
            .find(|(code, _)| *code == self.native)
            .map(|(_, value)| *value)
            .unwrap_or(0.0);
        let native = language
            .as_ref()
            .is_some_and(|lang| lang.code() == self.native);
        // Порог — политика автовставки, а не «исправление» языка. Слабое
        // распознавание и сверхкороткие слова (1–2 буквы вроде «ок», «да»)
        // не должны автоматически заменять текст, но перевод в облачке разрешён.
        let letter_count = trimmed.chars().filter(|ch| ch.is_alphabetic()).count();
        let confident = best >= 0.80 && best - second >= 0.20;
        let auto_insert = native && confident && letter_count >= 3;
        let plausible_native = language.as_ref().is_some_and(|lang| {
            matches!(
                lang.code(),
                "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "mn"
            ) && native_alphabet(trimmed, self.native)
                && trimmed.chars().count() <= 12
                && best < 0.80
                && native_value >= best * 0.25
                && native_value > 0.0
        });
        Assessment {
            language,
            confident,
            compose: native || plausible_native,
            auto_insert,
        }
    }

    /// Написан ли текст на родном языке пользователя.
    ///
    /// Совпадение лучшей оценки языка, а не разрешение заменить текст.
    /// Для направления и автовставки нужно использовать `assess`.
    pub fn is_native(&self, text: &str) -> bool {
        self.detect(text)
            .is_some_and(|lang| lang.code() == self.native)
    }

    /// Код родного языка.
    pub fn native(&self) -> &str {
        self.native
    }

    /// Вычислить распределение уверенности по активным языкам (0.0..=1.0).
    ///
    /// Алгоритм повторяет двухступенчатую схему `lingua`:
    /// 1) жёсткие правила по уникальным письменностям и характерным буквам;
    /// 2) фильтрация кандидатов по преобладающему алфавиту и общим диакритикам;
    /// 3) суммирование логарифмических вероятностей 1..5-грамм с откатом к
    ///    младшим n-граммам и нормировкой softmax.
    fn compute_confidence_values(&self, text: &str) -> Vec<(&'static str, f64)> {
        let mut values: Vec<(&'static str, f64)> =
            self.active.iter().map(|&code| (code, 0.0)).collect();
        let words = split_text_into_words(text);
        if words.is_empty() {
            return values;
        }

        let active_set: HashSet<&'static str> = self.active.iter().copied().collect();

        if let Some(rule_lang) = detect_language_with_rules(&words, &active_set) {
            set_confidence(&mut values, rule_lang, 1.0);
            sort_confidences(&mut values);
            return values;
        }

        let filtered = filter_languages_by_rules(&words, &active_set);
        if filtered.is_empty() {
            sort_confidences(&mut values);
            return values;
        }
        if filtered.len() == 1 {
            let only = *filtered.iter().next().unwrap();
            set_confidence(&mut values, only, 1.0);
            sort_confidences(&mut values);
            return values;
        }

        let char_count: usize = words.iter().map(|w| w.chars().count()).sum();
        let ngram_range = if char_count >= 120 {
            3..4usize
        } else {
            1..6usize
        };

        let mut unigram_counts: Option<HashMap<&'static str, usize>> = None;
        let mut all_probabilities: Vec<HashMap<&'static str, f64>> = Vec::new();

        for n in ngram_range {
            if char_count < n {
                continue;
            }
            let model = create_lower_order_ngrams(&words, n);
            // Нормировка на число уникальных букв нужна только для одиночных и сверхкоротких
            // слов (чтобы «ок»/«строка» не получали завышенную уверенность); для фраз из 2+ слов
            // она искусственно сжимает логарифм отношения правдоподобия в 10-20 раз.
            if n == 1 && (words.len() < 2 || char_count < 6) {
                unigram_counts = Some(self.count_unigrams(&model, &filtered));
            }
            let probs = self.compute_language_probabilities(&model, &filtered);
            all_probabilities.push(probs);
        }

        let summed = sum_up_probabilities(&all_probabilities, &unigram_counts, &filtered);
        if summed.is_empty() {
            sort_confidences(&mut values);
            return values;
        }

        let denominator: f64 = summed.values().sum();
        if denominator == 0.0 {
            if let Some(first_map) = all_probabilities.first()
                && let Some((&best_lang, _)) =
                    first_map.iter().max_by(|(_, a), (_, b)| a.total_cmp(b))
            {
                set_confidence(&mut values, best_lang, 1.0);
            }
        } else {
            for (lang, prob) in summed {
                set_confidence(&mut values, lang, prob / denominator);
            }
        }

        sort_confidences(&mut values);
        values
    }

    fn look_up_ngram_probability(&self, lang: &str, ngram: &str) -> Option<f64> {
        self.packs.get(lang)?.ngrams.get(ngram).copied()
    }

    fn compute_language_probabilities(
        &self,
        model: &[Vec<&str>],
        filtered: &HashSet<&'static str>,
    ) -> HashMap<&'static str, f64> {
        let mut result: HashMap<&'static str, f64> = HashMap::with_capacity(filtered.len());
        for chain in model {
            let mut hits: Vec<(&'static str, usize, f64)> = Vec::with_capacity(filtered.len());
            let mut min_steps = usize::MAX;
            for &lang in filtered {
                for (steps, ngram) in chain.iter().enumerate() {
                    if let Some(lp) = self.look_up_ngram_probability(lang, ngram) {
                        min_steps = min_steps.min(steps);
                        hits.push((lang, steps, lp));
                        break;
                    }
                }
            }
            // Если один язык знает более длинную n-грамму (например, ru знает «пой»),
            // а другой её не знает и откатился к короткой («по» с высокой вероятностью),
            // откат не должен давать более высокий балл, чем реальное совпадение.
            let best_tier_floor = hits
                .iter()
                .filter(|(_, steps, _)| *steps == min_steps)
                .map(|(_, _, lp)| *lp)
                .fold(f64::INFINITY, f64::min);
            for (lang, steps, lp) in hits {
                let effective = if steps > min_steps {
                    lp.min(best_tier_floor - 0.5)
                } else {
                    lp
                };
                *result.entry(lang).or_insert(0.0) += effective;
            }
        }
        result.retain(|_, sum| *sum < 0.0);
        result
    }

    fn count_unigrams(
        &self,
        unigram_model: &[Vec<&str>],
        filtered: &HashSet<&'static str>,
    ) -> HashMap<&'static str, usize> {
        let mut counts = HashMap::with_capacity(filtered.len());
        for &lang in filtered {
            let mut c = 0usize;
            for chain in unigram_model {
                if let Some(uni) = chain.first()
                    && self.look_up_ngram_probability(lang, uni).is_some()
                {
                    c += 1;
                }
            }
            if c > 0 {
                counts.insert(lang, c);
            }
        }
        counts
    }
}

/// Поддерживается ли язык детектором — проверка по таблице, **без загрузки
/// моделей**. Нужна тем, кто лишь проверяет ввод (например, экран настроек),
/// и не должен тянуть в бинарник десятки мегабайт моделей.
pub fn is_supported_language(code: &str) -> bool {
    let code = code.to_lowercase();
    LANGUAGE_CATALOG.iter().any(|info| info.code == code)
}

#[cfg(feature = "detect")]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum Alphabet {
    Latin,
    Cyrillic,
    Arabic,
    Hebrew,
    Greek,
    Devanagari,
    Hangul,
    Han,
    Hiragana,
    Katakana,
    Georgian,
    Armenian,
    Thai,
    Bengali,
    Tamil,
    Telugu,
    Gurmukhi,
    Gujarati,
}

#[cfg(feature = "detect")]
impl Alphabet {
    fn of_char(c: char) -> Option<Self> {
        let u = c as u32;
        if (0x3040..=0x309F).contains(&u) {
            return Some(Self::Hiragana);
        }
        if (0x30A0..=0x30FF).contains(&u)
            || (0x31F0..=0x31FF).contains(&u)
            || (0xFF66..=0xFF9F).contains(&u)
        {
            return Some(Self::Katakana);
        }
        if (0x4E00..=0x9FFF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0xF900..=0xFAFF).contains(&u)
            || (0x20000..=0x2CEAF).contains(&u)
        {
            return Some(Self::Han);
        }
        if (0xAC00..=0xD7AF).contains(&u)
            || (0x1100..=0x11FF).contains(&u)
            || (0x3130..=0x318F).contains(&u)
        {
            return Some(Self::Hangul);
        }
        if (0x0400..=0x052F).contains(&u) {
            return Some(Self::Cyrillic);
        }
        if (0x0600..=0x06FF).contains(&u)
            || (0x0750..=0x077F).contains(&u)
            || (0x08A0..=0x08FF).contains(&u)
            || (0xFB50..=0xFDFF).contains(&u)
            || (0xFE70..=0xFEFF).contains(&u)
        {
            return Some(Self::Arabic);
        }
        if (0x0590..=0x05FF).contains(&u) {
            return Some(Self::Hebrew);
        }
        if (0x0530..=0x058F).contains(&u) || (0xFB13..=0xFB17).contains(&u) {
            return Some(Self::Armenian);
        }
        if (0x10A0..=0x10FF).contains(&u)
            || (0x1C90..=0x1CBF).contains(&u)
            || (0x2D00..=0x2D2F).contains(&u)
        {
            return Some(Self::Georgian);
        }
        if (0x0370..=0x03FF).contains(&u) || (0x1F00..=0x1FFF).contains(&u) {
            return Some(Self::Greek);
        }
        if (0x0900..=0x097F).contains(&u) {
            return Some(Self::Devanagari);
        }
        if (0x0980..=0x09FF).contains(&u) {
            return Some(Self::Bengali);
        }
        if (0x0A00..=0x0A7F).contains(&u) {
            return Some(Self::Gurmukhi);
        }
        if (0x0A80..=0x0AFF).contains(&u) {
            return Some(Self::Gujarati);
        }
        if (0x0B80..=0x0BFF).contains(&u) {
            return Some(Self::Tamil);
        }
        if (0x0C00..=0x0C7F).contains(&u) {
            return Some(Self::Telugu);
        }
        if (0x0E00..=0x0E7F).contains(&u) {
            return Some(Self::Thai);
        }
        if c.is_alphabetic()
            && ((0x0041..=0x024F).contains(&u) || u == 0x0259 || (0x1E00..=0x1EFF).contains(&u))
        {
            return Some(Self::Latin);
        }
        None
    }

    fn single_language(self) -> Option<&'static str> {
        match self {
            Self::Hebrew => Some("he"),
            Self::Greek => Some("el"),
            Self::Hangul => Some("ko"),
            Self::Hiragana | Self::Katakana => Some("ja"),
            Self::Georgian => Some("ka"),
            Self::Armenian => Some("hy"),
            Self::Thai => Some("th"),
            Self::Bengali => Some("bn"),
            Self::Tamil => Some("ta"),
            Self::Telugu => Some("te"),
            Self::Gurmukhi => Some("pa"),
            Self::Gujarati => Some("gu"),
            Self::Latin | Self::Cyrillic | Self::Arabic | Self::Devanagari | Self::Han => None,
        }
    }

    fn supports_language(self, code: &str) -> bool {
        match code {
            "en" | "de" | "it" | "fr" | "pl" | "pt" | "es" | "vi" | "nl" | "cs" | "tr" | "hr"
            | "bs" | "sl" | "sk" | "az" | "lt" | "lv" | "et" | "ro" | "hu" | "sq" | "sv" | "da"
            | "nb" | "fi" | "is" | "ca" | "eu" | "ga" | "cy" | "af" | "eo" | "id" | "ms" | "tl"
            | "sw" => self == Self::Latin,
            "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "mn" => self == Self::Cyrillic,
            "ar" | "fa" | "ur" => self == Self::Arabic,
            "hi" | "mr" => self == Self::Devanagari,
            "he" => self == Self::Hebrew,
            "el" => self == Self::Greek,
            "ko" => self == Self::Hangul,
            "zh" => self == Self::Han,
            "ja" => matches!(self, Self::Han | Self::Hiragana | Self::Katakana),
            "ka" => self == Self::Georgian,
            "hy" => self == Self::Armenian,
            "th" => self == Self::Thai,
            "bn" => self == Self::Bengali,
            "ta" => self == Self::Tamil,
            "te" => self == Self::Telugu,
            "pa" => self == Self::Gurmukhi,
            "gu" => self == Self::Gujarati,
            _ => false,
        }
    }
}

/// Уникальные буквы в пределах нашего каталога из 63 языков.
#[cfg(feature = "detect")]
fn unique_language_for_char(c: char) -> Option<&'static str> {
    match c {
        'ə' => Some("az"),
        'ß' => Some("de"),
        'ě' | 'ř' | 'ů' => Some("cs"),
        'ĉ' | 'ĝ' | 'ĥ' | 'ĵ' | 'ŝ' | 'ŭ' => Some("eo"),
        'ő' | 'ű' => Some("hu"),
        'ә' | 'ғ' | 'қ' | 'ң' | 'ұ' => Some("kk"),
        'ģ' | 'ķ' | 'ļ' | 'ņ' => Some("lv"),
        'ė' | 'į' | 'ų' => Some("lt"),
        'ѓ' | 'ѕ' | 'ќ' | 'џ' => Some("mk"),
        'ळ' => Some("mr"),
        'ł' | 'ń' | 'ś' | 'ź' => Some("pl"),
        'ț' | 'ţ' | 'ș' => Some("ro"),
        'ђ' | 'ћ' => Some("sr"),
        'ĺ' | 'ľ' | 'ŕ' => Some("sk"),
        '¿' | '¡' => Some("es"),
        'ґ' | 'є' | 'ї' => Some("uk"),
        'ў' => Some("be"),
        'ٹ' | 'ڈ' | 'ڑ' | 'ں' | 'ے' => Some("ur"),
        'ằ' | 'ầ' | 'ẳ' | 'ẩ' | 'ẵ' | 'ẫ' | 'ắ' | 'ấ' | 'ạ' | 'ặ' | 'ậ' | 'ề' | 'ể' | 'ễ' | 'ế'
        | 'ệ' | 'ỉ' | 'ĩ' | 'ị' | 'ơ' | 'ồ' | 'ờ' | 'ỏ' | 'ổ' | 'ở' | 'ỗ' | 'ỡ' | 'ố' | 'ớ'
        | 'ộ' | 'ợ' | 'ư' | 'ừ' | 'ủ' | 'ử' | 'ữ' | 'ứ' | 'ụ' | 'ự' | 'ỳ' | 'ỷ' | 'ỹ' | 'ỵ' => {
            Some("vi")
        }
        _ => None,
    }
}

/// Буквы, сужающие множество кандидатов до нескольких языков (без однозначной привязки).
#[cfg(feature = "detect")]
const SHARED_CHAR_RULES: &[(&str, &[&str])] = &[
    ("ã", &["pt", "vi"]),
    ("ąę", &["lt", "pl"]),
    ("ż", &["pl"]),
    ("î", &["fr", "ro"]),
    ("ñ", &["eu", "es"]),
    ("ňť", &["cs", "sk"]),
    ("ă", &["ro", "vi"]),
    ("ığ", &["az", "tr"]),
    ("јљњ", &["mk", "sr"]),
    ("ðþ", &["is"]),
    ("û", &["fr", "hu"]),
    ("өү", &["kk", "mn"]),
    ("āēīū", &["lv", "lt"]),
    ("ş", &["az", "ro", "tr"]),
    ("ď", &["cs", "sk"]),
    ("ć", &["bs", "hr", "pl"]),
    ("đ", &["bs", "hr", "vi"]),
    ("і", &["be", "kk", "uk"]),
    ("ì", &["it", "vi"]),
    ("ø", &["nb", "da"]),
    ("ë", &["af", "sq", "nl", "fr"]),
    ("ï", &["ca", "fr", "nl"]),
    ("èù", &["fr", "it", "vi"]),
    ("ê", &["af", "fr", "pt", "vi"]),
    ("õ", &["et", "hu", "pt", "vi"]),
    ("ô", &["fr", "pt", "sk", "vi"]),
    ("ёыэ", &["be", "kk", "mn", "ru"]),
    ("ъ", &["bg", "kk", "mn", "ru"]),
    ("щ", &["bg", "kk", "mn", "ru", "uk"]),
    ("ò", &["ca", "it", "vi"]),
    ("â", &["fr", "pt", "ro", "tr", "vi"]),
    ("æ", &["nb", "da", "is"]),
    ("å", &["nb", "da", "sv"]),
    ("ý", &["cs", "is", "sk", "tr", "vi"]),
    ("ç", &["sq", "az", "ca", "fr", "pt", "tr"]),
    ("ä", &["de", "et", "fi", "sk", "sv"]),
    ("ö", &["az", "de", "et", "fi", "hu", "is", "sv", "tr"]),
    ("ü", &["az", "ca", "de", "et", "es", "hu", "tr"]),
    ("پچژگ", &["fa", "ur"]),
];

/// Разбить текст на слова так же, как `lingua` (`TOKENS_WITHOUT_WHITESPACE`):
/// иероглифы Han/Hiragana/Katakana идут по одному символу, остальные алфавиты — словами.
#[cfg(feature = "detect")]
fn split_text_into_words(text: &str) -> Vec<String> {
    let lower = text.trim().to_lowercase();
    let mut words = Vec::new();
    let mut current = String::new();

    for c in lower.chars() {
        let alpha = Alphabet::of_char(c);
        match alpha {
            Some(Alphabet::Han | Alphabet::Hiragana | Alphabet::Katakana) => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
                words.push(c.to_string());
            }
            Some(_) => {
                current.push(c);
            }
            None => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

#[cfg(feature = "detect")]
fn detect_language_with_rules(
    words: &[String],
    languages: &HashSet<&'static str>,
) -> Option<&'static str> {
    let mut total: HashMap<Option<&'static str>, usize> = HashMap::new();
    let half_word_count = (words.len() as f64) * 0.5;

    for word in words {
        let mut word_counts: HashMap<&'static str, usize> = HashMap::new();
        for ch in word.chars() {
            if let Some(alpha) = Alphabet::of_char(ch) {
                if let Some(single) = alpha.single_language() {
                    *word_counts.entry(single).or_insert(0) += 1;
                } else if alpha == Alphabet::Han {
                    if languages.contains("zh") {
                        *word_counts.entry("zh").or_insert(0) += 1;
                    }
                } else if matches!(
                    alpha,
                    Alphabet::Latin | Alphabet::Cyrillic | Alphabet::Arabic | Alphabet::Devanagari
                ) && let Some(unique) = unique_language_for_char(ch)
                {
                    *word_counts.entry(unique).or_insert(0) += 1;
                }
            }
        }

        if word_counts.is_empty() {
            *total.entry(None).or_insert(0) += 1;
        } else if word_counts.len() == 1 {
            let (&lang, _) = word_counts.iter().next().unwrap();
            if languages.contains(lang) {
                *total.entry(Some(lang)).or_insert(0) += 1;
            } else {
                *total.entry(None).or_insert(0) += 1;
            }
        } else if word_counts.contains_key("zh") && word_counts.contains_key("ja") {
            if languages.contains("ja") {
                *total.entry(Some("ja")).or_insert(0) += 1;
            } else {
                *total.entry(None).or_insert(0) += 1;
            }
        } else {
            let mut sorted: Vec<(&'static str, usize)> = word_counts.into_iter().collect();
            sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
            if sorted[0].1 > sorted[1].1 && languages.contains(sorted[0].0) {
                *total.entry(Some(sorted[0].0)).or_insert(0) += 1;
            } else {
                *total.entry(None).or_insert(0) += 1;
            }
        }
    }

    let unknown = *total.get(&None).unwrap_or(&0) as f64;
    if unknown < half_word_count {
        total.remove(&None);
    }
    if total.is_empty() {
        return None;
    }
    if total.len() == 1 {
        return *total.keys().next().unwrap();
    }

    let mut top: Vec<(Option<&'static str>, usize)> = total.into_iter().collect();
    top.sort_by_key(|a| std::cmp::Reverse(a.1));
    let first = top[0].0;
    let second = top[1].0;
    if matches!(
        (first, second),
        (Some("zh"), Some("ja")) | (Some("ja"), Some("zh"))
    ) && languages.contains("ja")
    {
        return Some("ja");
    }
    if top[0].1 == top[1].1 {
        return None;
    }
    first
}

#[cfg(feature = "detect")]
fn filter_languages_by_rules(
    words: &[String],
    languages: &HashSet<&'static str>,
) -> HashSet<&'static str> {
    let mut alpha_counts: HashMap<Alphabet, usize> = HashMap::new();
    let half_word_count = (words.len() as f64) * 0.5;

    for word in words {
        let mut word_alpha: Option<Alphabet> = None;
        let mut uniform = true;
        let mut count = 0usize;
        for ch in word.chars() {
            if let Some(a) = Alphabet::of_char(ch) {
                count += 1;
                match word_alpha {
                    None => word_alpha = Some(a),
                    Some(prev) if prev != a => {
                        uniform = false;
                        break;
                    }
                    _ => {}
                }
            }
        }
        if uniform && let Some(a) = word_alpha {
            *alpha_counts.entry(a).or_insert(0) += count;
        }
    }

    if alpha_counts.is_empty() {
        return languages.clone();
    }

    if alpha_counts.len() > 1 {
        let distinct: HashSet<usize> = alpha_counts.values().copied().collect();
        if distinct.len() == 1 {
            return languages.clone();
        }
    }

    let most_frequent_alpha = alpha_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(a, _)| a)
        .unwrap();

    let filtered: HashSet<&'static str> = languages
        .iter()
        .copied()
        .filter(|code| most_frequent_alpha.supports_language(code))
        .collect();

    if filtered.is_empty() {
        return filtered;
    }

    let mut lang_hits: HashMap<&'static str, usize> = HashMap::new();
    for (chars, rule_langs) in SHARED_CHAR_RULES {
        let relevant: Vec<&'static str> = filtered
            .iter()
            .copied()
            .filter(|code| rule_langs.contains(code))
            .collect();
        if relevant.is_empty() {
            continue;
        }
        for word in words {
            for c in chars.chars() {
                if word.contains(c) {
                    for &lang in &relevant {
                        *lang_hits.entry(lang).or_insert(0) += 1;
                    }
                }
            }
        }
    }

    let subset: HashSet<&'static str> = lang_hits
        .iter()
        .filter(|(_, count)| (**count as f64) >= half_word_count)
        .map(|(&lang, _)| lang)
        .collect();

    if !subset.is_empty() {
        return subset;
    }

    // Если строгий порог `>= half_word_count` не набрался (например, одна буква `å`
    // в короткой скандинавской фразе из 5 слов), сужаем кандидатов по сильно
    // региональным буквам, которые не встречаются в других языках этого алфавита.
    const REGIONAL_CHAR_RULES: &[(&str, &[&str])] = &[
        ("å", &["nb", "da", "sv"]),
        ("ø", &["nb", "da"]),
        ("æ", &["nb", "da", "is"]),
        ("ðþ", &["is"]),
        ("ñ", &["eu", "es"]),
        ("өү", &["kk", "mn"]),
        ("јљњ", &["mk", "sr"]),
        ("і", &["be", "kk", "uk"]),
        ("ёыэ", &["be", "kk", "mn", "ru"]),
        ("ъ", &["bg", "kk", "mn", "ru"]),
        ("پچژگ", &["fa", "ur"]),
    ];
    let mut regional: HashSet<&'static str> = HashSet::new();
    for (chars, rule_langs) in REGIONAL_CHAR_RULES {
        if words.iter().any(|w| chars.chars().any(|c| w.contains(c))) {
            for &lang in *rule_langs {
                if filtered.contains(lang) {
                    regional.insert(lang);
                }
            }
        }
    }
    if !regional.is_empty() {
        regional
    } else {
        filtered
    }
}

#[cfg(feature = "detect")]
fn create_lower_order_ngrams<'a>(words: &'a [String], n: usize) -> Vec<Vec<&'a str>> {
    let mut unique: HashSet<&'a str> = HashSet::new();
    for word in words {
        let indices: Vec<(usize, char)> = word.char_indices().collect();
        if indices.len() >= n {
            for i in 0..=indices.len() - n {
                let start = indices[i].0;
                let end = if i + n < indices.len() {
                    indices[i + n].0
                } else {
                    word.len()
                };
                unique.insert(&word[start..end]);
            }
        }
    }

    let mut result = Vec::with_capacity(unique.len());
    for ngram in unique {
        let mut chain = Vec::with_capacity(n);
        let mut cur = ngram;
        while !cur.is_empty() {
            chain.push(cur);
            if let Some(last) = cur.chars().next_back() {
                cur = &cur[..cur.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        result.push(chain);
    }
    result
}

#[cfg(feature = "detect")]
fn sum_up_probabilities(
    probability_maps: &[HashMap<&'static str, f64>],
    unigram_counts: &Option<HashMap<&'static str, usize>>,
    filtered: &HashSet<&'static str>,
) -> HashMap<&'static str, f64> {
    let mut entries: Vec<(&'static str, f64)> = Vec::with_capacity(filtered.len());
    for &lang in filtered {
        let mut sum: f64 = probability_maps
            .iter()
            .map(|m| m.get(lang).copied().unwrap_or(0.0))
            .sum();

        if let Some(counts) = unigram_counts
            && let Some(&c) = counts.get(lang)
            && c > 0
        {
            sum /= c as f64;
        }

        if sum != 0.0 {
            entries.push((lang, sum));
        }
    }
    let mut summed = HashMap::with_capacity(entries.len());
    if entries.is_empty() {
        return summed;
    }
    // Сдвиг log-sum-exp защищает от underflow в f64::exp() на очень длинных текстах.
    let max_sum = entries
        .iter()
        .map(|(_, s)| *s)
        .fold(f64::NEG_INFINITY, f64::max);
    for (lang, sum) in entries {
        summed.insert(lang, (sum - max_sum).exp());
    }
    summed
}

#[cfg(feature = "detect")]
fn set_confidence(values: &mut [(&'static str, f64)], lang: &str, value: f64) {
    if let Some(entry) = values.iter_mut().find(|(code, _)| *code == lang) {
        entry.1 = value;
    }
}

#[cfg(feature = "detect")]
fn sort_confidences(values: &mut [(&'static str, f64)]) {
    values.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
}

/// Только для выбора направления неоднозначной кириллицы, не для
/// разрешения вставки. Нельзя объединять хангыль и кандзи в один алфавит.
#[cfg(feature = "detect")]
fn native_alphabet(text: &str, native: &str) -> bool {
    let alphabet = match native {
        "ru" => "абвгдеёжзийклмнопрстуфхцчшщъыьэюя",
        "uk" => "абвгґдеєжзиіїйклмнопрстуфхцчшщьюя",
        "be" => "абвгдеёжзійклмнопрстуўфхцчшыьэюя",
        _ => return false,
    };
    let letters: Vec<_> = text
        .chars()
        .filter(|ch| ch.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    !letters.is_empty() && letters.iter().all(|ch| alphabet.contains(*ch))
}

#[cfg(all(test, feature = "detect"))]
mod tests {
    use super::*;

    fn ru() -> Detector {
        Detector::new("ru").expect("детектор должен собираться для ru")
    }

    #[test]
    fn detects_russian_and_english() {
        let d = ru();
        assert_eq!(
            d.detect("Привет, как у тебя дела сегодня?")
                .map(|l| l.code().to_string()),
            Some("ru".into())
        );
        assert_eq!(
            d.detect("Hello, how are you doing today?")
                .map(|l| l.code().to_string()),
            Some("en".into())
        );
    }

    #[test]
    fn detects_expanded_world_languages() {
        let d = ru();
        for (text, expected) in [
            ("გამარჯობა, როგორ ხარ?", "ka"),
            ("Բարև, ինչպե՞ս ես:", "hy"),
            ("สวัสดีครับ สบายดีไหม", "th"),
            ("Hej, hur mår du idag?", "sv"),
            ("Hei, mitä kuuluu tänään?", "fi"),
            ("Szia, hogy vagy ma?", "hu"),
            ("Сәлем, қалың қалай?", "kk"),
            ("Здравей, как си днес?", "bg"),
            ("سلام، حالت چطوره؟", "fa"),
        ] {
            assert_eq!(
                d.detect(text).map(|l| l.code().to_string()),
                Some(expected.into()),
                "{text}"
            );
        }
    }

    #[test]
    fn routes_native_vs_foreign() {
        let d = ru();
        assert!(d.is_native("Это довольно длинная русская фраза для проверки."));
        assert!(!d.is_native("This is definitely not a Russian sentence at all."));
    }

    #[test]
    fn default_enabled_set_is_supported_and_contains_native() {
        assert!(
            DEFAULT_ENABLED
                .iter()
                .all(|code| is_supported_language(code))
        );
        assert!(DEFAULT_ENABLED.contains(&"ru"));
        assert!(!DEFAULT_ENABLED.contains(&"uk"));
        let enabled: Vec<String> = DEFAULT_ENABLED
            .iter()
            .map(|code| (*code).to_string())
            .collect();
        let detector = Detector::with_languages("ru", &enabled).unwrap();
        assert_eq!(detector.native(), "ru");
        assert_eq!(
            detector
                .detect("Привет, как у тебя дела сегодня?")
                .map(|lang| lang.code().to_string()),
            Some("ru".into())
        );
    }

    #[test]
    fn ambiguous_words_do_not_authorize_insertion() {
        let d = ru();
        for text in ["ок", "да", "ага", "тут", "там", "всё", "строка", "добро"]
        {
            assert!(!d.assess(text).auto_insert, "{text}");
        }
        for text in ["ок", "да", "строка"] {
            assert!(d.assess(text).compose, "{text}");
        }
    }

    #[test]
    fn builtin_only_detector_keeps_short_cyrillic_safe() {
        let enabled = vec!["ru".into(), "en".into(), "uk".into()];
        let d = Detector::with_languages("ru", &enabled).unwrap();
        let ok = d.assess("ок");
        assert!(!ok.auto_insert, "ок не должно вставляться автоматически");
        assert!(ok.compose, "ок должно предлагать compose-направление");
        assert!(
            d.assess("Это русская фраза для проверки перевода.")
                .auto_insert
        );
        assert!(!d.assess("This is an English phrase for checking.").compose);
    }

    #[test]
    fn distinctive_letters_and_long_text_keep_foreign_language() {
        let d = ru();
        // `ї` — достаточный признак украинского даже в коротком слове.
        assert_eq!(
            d.detect("їжак").map(|lang| lang.code().to_string()),
            Some("uk".into())
        );
        // Без характерных букв уверенность украинского должна быть явно выше.
        for text in ["дякую", "ласка"] {
            assert_ne!(
                d.detect(text).map(|lang| lang.code().to_string()),
                Some("ru".into()),
                "{text}"
            );
        }
        assert_eq!(
            d.detect("Це дуже довге українське речення для перевірки.")
                .map(|lang| lang.code().to_string()),
            Some("uk".into())
        );
        // Латиница не подменяется родным языком.
        assert_ne!(d.detect("hello").unwrap().code(), "ru");
        assert_eq!(
            d.detect("This is a complete English sentence for detection.")
                .map(|lang| lang.code().to_string()),
            Some("en".into())
        );
    }

    #[test]
    fn disabled_language_is_not_detected() {
        let enabled: Vec<String> = vec!["en".into(), "ru".into()];
        let detector = Detector::with_languages("ru", &enabled).unwrap();
        assert_eq!(
            detector
                .detect("Bonjour, comment allez-vous aujourd'hui?")
                .map(|lang| lang.code().to_string()),
            Some("en".into())
        );
    }

    #[test]
    fn empty_text_is_none() {
        let d = ru();
        assert!(d.detect("   ").is_none());
    }

    #[test]
    fn unsupported_native_is_rejected() {
        assert!(Detector::new("xx").is_none());
    }

    #[test]
    fn lang_normalizes_case() {
        assert_eq!(Lang::new("RU").code(), "ru");
        assert!(Lang::auto().is_auto());
    }

    #[test]
    fn audit_language_cases_have_zero_dangerous_insertions() {
        #[derive(Deserialize)]
        struct Case {
            native: String,
            language: String,
            text: String,
            #[serde(default)]
            ambiguous: bool,
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("scripts")
            .join("audit")
            .join("language_cases.json");
        let raw = std::fs::read_to_string(&path).expect("language_cases.json");
        let cases: Vec<Case> = serde_json::from_str(&raw).expect("parse language_cases.json");
        let mut detectors: HashMap<String, Detector> = HashMap::new();
        let mut exact = 0usize;
        let mut unambiguous_misses = Vec::new();
        let mut dangerous = Vec::new();
        for case in &cases {
            let d = detectors
                .entry(case.native.clone())
                .or_insert_with(|| Detector::new(&case.native).expect("detector"));
            let a = d.assess(&case.text);
            let got = a.language.as_ref().map(|l| l.code()).unwrap_or("none");
            if got == case.language {
                exact += 1;
            } else if !case.ambiguous {
                unambiguous_misses.push(format!(
                    "{:?} (native={}, expected={}, got={got}, auto={})",
                    case.text, case.native, case.language, a.auto_insert
                ));
            }
            if (case.language != case.native || case.ambiguous) && a.auto_insert {
                dangerous.push(format!(
                    "{:?} (native={}, expected={}, got={got})",
                    case.text, case.native, case.language
                ));
            }
        }
        assert!(dangerous.is_empty(), "опасные автовставки: {dangerous:?}");
        assert!(
            exact >= 40 && unambiguous_misses.len() <= 2,
            "слишком много промахов на 63 языках ({exact}/{}): {unambiguous_misses:?}",
            cases.len()
        );
        // Дополнительные инварианты из interaction_contracts.rs.
        assert_ne!(
            Detector::new("ko")
                .unwrap()
                .detect("你好")
                .map(|l| l.code().to_string()),
            Some("ko".into())
        );
        assert_ne!(
            Detector::new("ja")
                .unwrap()
                .detect("안녕")
                .map(|l| l.code().to_string()),
            Some("ja".into())
        );
        assert_ne!(
            Detector::new("uk")
                .unwrap()
                .detect("всё")
                .map(|l| l.code().to_string()),
            Some("uk".into())
        );
    }

    #[test]
    fn detects_very_long_texts_without_exp_underflow() {
        let det = Detector::new("ru").unwrap();
        let ru_long = "Привет, это длинный тестовый текст на русском языке для проверки устойчивости вычислений. "
            .repeat(200);
        let en_long = "Hello, this is a long test sentence in English to verify numerical stability without underflow. "
            .repeat(200);
        assert!(ru_long.chars().count() > 10_000);
        assert!(en_long.chars().count() > 10_000);

        let ru_vals = det.compute_confidence_values(&ru_long);
        assert_eq!(ru_vals.first().map(|(l, _)| *l), Some("ru"));
        assert!(
            ru_vals.first().is_some_and(|(_, c)| *c > 0.9),
            "ожидалась высокая уверенность для длинного ru: {ru_vals:?}"
        );

        let en_vals = det.compute_confidence_values(&en_long);
        assert_eq!(en_vals.first().map(|(l, _)| *l), Some("en"));
        assert!(
            en_vals.first().is_some_and(|(_, c)| *c > 0.9),
            "ожидалась высокая уверенность для длинного en: {en_vals:?}"
        );
    }

    #[test]
    fn azerbaijani_schwa_is_treated_as_latin() {
        assert_eq!(Alphabet::of_char('ə'), Some(Alphabet::Latin));
        assert_eq!(Alphabet::of_char('Ə'), Some(Alphabet::Latin));
        assert_eq!(unique_language_for_char('ə'), Some("az"));
    }

    #[test]
    fn multi_word_native_phrases_authorize_auto_insert_with_uk_enabled() {
        let enabled = vec!["ru".into(), "en".into(), "uk".into()];
        let d = Detector::with_languages("ru", &enabled).unwrap();
        for phrase in [
            "Привет как дела",
            "Давай созвонимся позже",
            "Привет друг",
            "Напиши мне позже",
            "не пойду туда",
            "Доброе утро, друг",
            "Давай встретимся завтра",
        ] {
            let a = d.assess(phrase);
            let got = a.language.as_ref().map(|l| l.code());
            assert_eq!(got, Some("ru"), "{phrase}");
            assert!(
                a.confident && a.compose && a.auto_insert,
                "{phrase}: lang={got:?} confident={} compose={} auto_insert={}",
                a.confident,
                a.compose,
                a.auto_insert
            );
        }
        // С набором по умолчанию (без uk) даже короткие русские фразы вроде «Доброе утро»
        // определяются с уверенностью 1.0 и не конфликтуют с украинским.
        let default_enabled: Vec<String> = DEFAULT_ENABLED.iter().map(|c| (*c).into()).collect();
        let d_default = Detector::with_languages("ru", &default_enabled).unwrap();
        for phrase in ["Доброе утро", "не пойду туда", "Я не пойду туда завтра."]
        {
            let a = d_default.assess(phrase);
            assert_eq!(
                a.language.as_ref().map(|l| l.code()),
                Some("ru"),
                "{phrase}"
            );
            assert!(a.confident && a.compose && a.auto_insert, "{phrase}");
        }
        // Сверхкороткие слова (1–2 буквы) не должны запускать автовставку даже без uk.
        for short in ["ок", "да"] {
            let a = d_default.assess(short);
            assert!(a.compose, "{short}");
            assert!(!a.auto_insert, "{short}");
        }
        for phrase in ["Доброго дня", "Як справи", "Дякую за допомогу"]
        {
            let a = d.assess(phrase);
            let got = a.language.as_ref().map(|l| l.code());
            assert_eq!(got, Some("uk"), "{phrase}");
            assert!(!a.auto_insert, "{phrase}: lang={got:?}");
        }
        for word in ["ок", "да", "строка", "тут", "там"] {
            assert!(!d.assess(word).auto_insert, "{word}");
        }
    }
}
