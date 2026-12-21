//! Кэш переводов.
//!
//! Прямая атака на главное требование — скорость. Если фразу уже переводили
//! недавно, ответ отдаётся мгновенно, без обращения к сети. Кэш вытесняет
//! самые старые записи при переполнении (LRU — least recently used).

use std::num::NonZeroUsize;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use lru::LruCache;

/// Ключ кэша: важен не только текст, но и направление, движок и ревизия
/// настроек. Иначе смена модели или промпта отдавала бы старый перевод.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub engine: String,
    pub from: String,
    pub to: String,
    pub text: String,
    pub revision: u64,
}

impl Key {
    pub fn new(engine: &str, from: &str, to: &str, text: &str, revision: u64) -> Self {
        Self {
            engine: engine.into(),
            from: from.into(),
            to: to.into(),
            text: text.into(),
            revision,
        }
    }
}

/// Потокобезопасный LRU-кэш переводов.
pub struct TranslationCache {
    inner: Mutex<LruCache<Key, (Instant, String)>>,
}

pub const TRANSLATION_TTL: Duration = Duration::from_secs(15 * 60);

/// Краткоживущий результат для повторного хоткея. На диск уходит только
/// случайный идентификатор: ни исходник, ни перевод CLI сохранять не должен.
pub const RECENT_TTL: Duration = Duration::from_secs(8);

#[derive(Clone)]
pub struct RecentTranslation {
    pub translated: String,
    pub target: String,
    pub source: Option<String>,
    pub engine: String,
}

pub struct RecentTranslations {
    inner: Mutex<LruCache<String, (Instant, u64, RecentTranslation)>>,
}

impl Default for RecentTranslations {
    fn default() -> Self {
        Self {
            inner: Mutex::new(LruCache::new(NonZeroUsize::new(32).unwrap())),
        }
    }
}

impl RecentTranslations {
    pub fn put(&self, value: RecentTranslation, revision: u64) -> crate::Result<String> {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        let mut random = [0; 24];
        getrandom::fill(&mut random)
            .map_err(|_| crate::CoreError::Engine("cache", "нет источника случайности".into()))?;
        let token = URL_SAFE_NO_PAD.encode(random);
        self.inner
            .lock()
            .unwrap()
            .put(token.clone(), (Instant::now(), revision, value));
        Ok(token)
    }

    /// Только чтение памяти, без обращения к провайдерам и обновления TTL.
    pub fn get(&self, token: &str, revision: u64) -> Option<RecentTranslation> {
        let mut inner = self.inner.lock().unwrap();
        let (at, saved_revision, value) = inner.get(token)?;
        if at.elapsed() >= RECENT_TTL || *saved_revision != revision {
            inner.pop(token);
            return None;
        }
        Some(value.clone())
    }

    pub fn prune(&self) {
        let mut inner = self.inner.lock().unwrap();
        let expired: Vec<_> = inner
            .iter()
            .filter(|(_, (at, _, _))| at.elapsed() >= RECENT_TTL)
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            inner.pop(&key);
        }
    }

    pub fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }
}

impl TranslationCache {
    /// Создать кэш на `capacity` записей (минимум 1).
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).expect("capacity >= 1");
        Self {
            inner: Mutex::new(LruCache::new(cap)),
        }
    }

    /// Найти готовый перевод.
    pub fn get(&self, key: &Key) -> Option<String> {
        let mut inner = self.inner.lock().unwrap();
        let (at, value) = inner.get(key)?;
        if at.elapsed() >= TRANSLATION_TTL {
            inner.pop(key);
            return None;
        }
        Some(value.clone())
    }

    /// Положить перевод в кэш.
    pub fn put(&self, key: Key, value: String) {
        self.inner.lock().unwrap().put(key, (Instant::now(), value));
    }

    pub fn prune(&self) {
        let mut inner = self.inner.lock().unwrap();
        let expired: Vec<_> = inner
            .iter()
            .filter(|(_, (at, _))| at.elapsed() >= TRANSLATION_TTL)
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            inner.pop(&key);
        }
    }

    /// Забыть все переводы — например, после смены настроек движка.
    pub fn clear(&self) {
        self.inner.lock().unwrap().clear();
    }

    /// Текущее число записей.
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().len()
    }

    /// Кэш пуст?
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recent_value() -> RecentTranslation {
        RecentTranslation {
            translated: "private-result".into(),
            target: "en".into(),
            source: Some("ru".into()),
            engine: "google".into(),
        }
    }

    #[test]
    fn recent_tokens_are_random_and_revision_bound() {
        let cache = RecentTranslations::default();
        let first = cache.put(recent_value(), 7).unwrap();
        let second = cache.put(recent_value(), 7).unwrap();
        assert_ne!(first, second);
        assert!(!first.contains("private"));
        assert_eq!(cache.get(&first, 7).unwrap().translated, "private-result");
        assert!(cache.get(&first, 8).is_none());
        assert!(cache.get(&first, 7).is_none());
        cache.clear();
        assert!(cache.get(&second, 7).is_none());
    }

    #[test]
    fn recent_expiry_does_not_require_another_lookup() {
        let cache = RecentTranslations::default();
        let token = cache.put(recent_value(), 0).unwrap();
        cache.inner.lock().unwrap().get_mut(&token).unwrap().0 = Instant::now() - RECENT_TTL;
        cache.prune();
        assert!(cache.inner.lock().unwrap().is_empty());
        assert!(cache.get(&token, 0).is_none());
    }

    #[test]
    fn recent_lookup_does_not_extend_expiry() {
        let cache = RecentTranslations::default();
        let token = cache.put(recent_value(), 0).unwrap();
        let at = cache.inner.lock().unwrap().get(&token).unwrap().0;
        assert!(cache.get(&token, 0).is_some());
        assert_eq!(cache.inner.lock().unwrap().get(&token).unwrap().0, at);
    }

    #[test]
    fn stores_and_reads() {
        let cache = TranslationCache::new(2);
        let k = Key::new("mozhi", "en", "ru", "hello", 1);
        assert!(cache.get(&k).is_none());
        cache.put(k.clone(), "привет".into());
        assert_eq!(cache.get(&k).as_deref(), Some("привет"));
    }

    #[test]
    fn translations_are_expired_without_new_requests() {
        let cache = TranslationCache::new(2);
        let key = Key::new("google", "ru", "en", "private", 0);
        cache.put(key.clone(), "private translation".into());
        cache.inner.lock().unwrap().get_mut(&key).unwrap().0 = Instant::now() - TRANSLATION_TTL;
        cache.prune();
        assert!(cache.is_empty());
        assert!(cache.get(&key).is_none());
    }

    #[test]
    fn evicts_oldest_beyond_capacity() {
        let cache = TranslationCache::new(2);
        cache.put(Key::new("e", "en", "ru", "a", 1), "1".into());
        cache.put(Key::new("e", "en", "ru", "b", 1), "2".into());
        cache.put(Key::new("e", "en", "ru", "c", 1), "3".into()); // вытеснит "a"

        assert!(cache.get(&Key::new("e", "en", "ru", "a", 1)).is_none());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn direction_matters() {
        let cache = TranslationCache::new(4);
        cache.put(Key::new("mozhi", "en", "ru", "hi", 1), "привет".into());
        assert!(cache.get(&Key::new("mozhi", "ru", "en", "hi", 1)).is_none());
    }

    #[test]
    fn config_revision_invalidates_old_translations() {
        let cache = TranslationCache::new(4);
        cache.put(Key::new("llm", "en", "ru", "hi", 1), "старый стиль".into());
        assert!(
            cache.get(&Key::new("llm", "en", "ru", "hi", 2)).is_none(),
            "смена модели или промпта не должна отдавать старый перевод"
        );
        cache.clear();
        assert!(cache.is_empty());
    }
}
