//! Бюджет фолбэка общий для CLI и демона: не накапливаем минуты ожидания.

use std::time::Duration;

use tokio::time::Instant;

use super::{Engine, Request};
use crate::error::{CoreError, Result};

pub const MT_TIMEOUT: Duration = Duration::from_secs(5);
const MT_LONG_TIMEOUT: Duration = Duration::from_secs(30);
pub const LLM_TIMEOUT: Duration = Duration::from_secs(60);
pub use crate::TRANSLATION_TIMEOUT;
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

pub struct TranslationBudget {
    deadline: Instant,
}

impl Default for TranslationBudget {
    fn default() -> Self {
        Self {
            deadline: Instant::now() + TRANSLATION_TIMEOUT,
        }
    }
}

impl TranslationBudget {
    pub fn exhausted(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub async fn run(&self, engine: &dyn Engine, request: &Request) -> Result<String> {
        if self.exhausted() {
            return Err(CoreError::Engine(
                engine.id(),
                "исчерпан общий бюджет перевода".into(),
            ));
        }
        let per_engine = if engine.id() == "llm" {
            LLM_TIMEOUT
        } else if super::url_encoded_len(&request.text) > 3_000 {
            MT_LONG_TIMEOUT
        } else {
            MT_TIMEOUT
        };
        let deadline = self.deadline.min(Instant::now() + per_engine);
        tokio::time::timeout_at(deadline, engine.translate(request))
            .await
            .map_err(|_| {
                CoreError::Engine(engine.id(), "превышено время ожидания перевода".into())
            })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct FakeEngine {
        id: &'static str,
        delay: Duration,
        dropped: Arc<AtomicBool>,
        called: Arc<AtomicBool>,
    }

    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl Engine for FakeEngine {
        fn id(&self) -> &'static str {
            self.id
        }
        async fn translate(&self, _: &Request) -> Result<String> {
            self.called.store(true, Ordering::SeqCst);
            let _dropped = Dropped(self.dropped.clone());
            tokio::time::sleep(self.delay).await;
            Ok("перевод".into())
        }
    }

    fn engine(id: &'static str, delay: Duration) -> FakeEngine {
        FakeEngine {
            id,
            delay,
            dropped: Arc::default(),
            called: Arc::default(),
        }
    }

    fn request() -> Request {
        Request::new("hello", Lang::auto(), Lang::new("ru"))
    }

    #[tokio::test(start_paused = true)]
    async fn slow_mt_is_cancelled_and_fallback_can_run_after_five_seconds() {
        let budget = TranslationBudget::default();
        let slow = engine("google", Duration::from_secs(120));
        let start = Instant::now();
        assert!(budget.run(&slow, &request()).await.is_err());
        assert_eq!(start.elapsed(), MT_TIMEOUT);
        assert!(slow.dropped.load(Ordering::SeqCst));
        let fallback = engine("mozhi", Duration::from_millis(100));
        assert_eq!(budget.run(&fallback, &request()).await.unwrap(), "перевод");
        assert!(start.elapsed() < Duration::from_secs(6));
    }

    #[tokio::test(start_paused = true)]
    async fn llm_has_its_own_longer_budget() {
        let budget = TranslationBudget::default();
        let llm = engine("llm", Duration::from_secs(10));
        assert!(budget.run(&llm, &request()).await.is_ok());
        let budget = TranslationBudget::default();
        let slow = engine("llm", Duration::from_secs(120));
        let start = Instant::now();
        assert!(budget.run(&slow, &request()).await.is_err());
        assert_eq!(start.elapsed(), LLM_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn long_mt_text_uses_extended_timeout() {
        let budget = TranslationBudget::default();
        let slow = engine("google", Duration::from_secs(120));
        let long_req = Request::new("а".repeat(1_200), Lang::auto(), Lang::new("en"));
        assert!(super::super::url_encoded_len(&long_req.text) > 3_000);
        let start = Instant::now();
        assert!(budget.run(&slow, &long_req).await.is_err());
        assert_eq!(start.elapsed(), MT_LONG_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn fallback_cannot_extend_total_deadline_or_start_after_it() {
        let budget = TranslationBudget::default();
        tokio::time::advance(Duration::from_secs(68)).await;
        let slow = engine("google", Duration::from_secs(120));
        let start = Instant::now();
        assert!(budget.run(&slow, &request()).await.is_err());
        assert_eq!(start.elapsed(), Duration::from_secs(2));
        let unused = engine("mozhi", Duration::ZERO);
        assert!(budget.run(&unused, &request()).await.is_err());
        assert!(!unused.called.load(Ordering::SeqCst));
    }
}
