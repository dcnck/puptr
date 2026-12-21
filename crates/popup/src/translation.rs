//! Один сетевой worker на облачко: новый язык заменяет запрос, а не копит очередь.

use std::{future::Future, io};

use smithay_client_toolkit::reexports::calloop::channel;
use tokio::sync::watch;

use puptr_core::ipc::{self, Req, Resp};

#[derive(Debug)]
pub struct Update {
    pub id: u64,
    pub result: Result<String, String>,
    /// Движок, который реально ответил; пусто при ошибке.
    pub engine: String,
}

#[derive(Clone)]
struct Job {
    id: u64,
    text: String,
    target: String,
}

pub struct TranslationWorker {
    commands: watch::Sender<Option<Job>>,
    next_id: u64,
}

impl TranslationWorker {
    pub fn new(results: channel::Sender<Update>) -> io::Result<Self> {
        Self::spawn_with(results, ipc::call)
    }

    fn spawn_with<F, Fut>(results: channel::Sender<Update>, call: F) -> io::Result<Self>
    where
        F: Fn(Req) -> Fut + Send + 'static,
        Fut: Future<Output = puptr_core::Result<Resp>>,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (commands, receiver) = watch::channel::<Option<Job>>(None);
        std::thread::Builder::new()
            .name("puptr-translation".into())
            .spawn(move || runtime.block_on(run(receiver, results, call)))?;
        Ok(Self {
            commands,
            next_id: 0,
        })
    }

    pub fn request(&mut self, text: String, target: String) -> Result<u64, String> {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.commands
            .send(Some(Job { id, text, target }))
            .map_err(|_| "поток перевода завершился".to_string())?;
        Ok(id)
    }
}

async fn run<F, Fut>(
    mut receiver: watch::Receiver<Option<Job>>,
    results: channel::Sender<Update>,
    call: F,
) where
    F: Fn(Req) -> Fut,
    Fut: Future<Output = puptr_core::Result<Resp>>,
{
    while receiver.changed().await.is_ok() {
        loop {
            let Some(job) = receiver.borrow_and_update().clone() else {
                break;
            };
            let request = Req::Translate {
                text: job.text,
                from: "auto".into(),
                to: job.target,
                engine: None,
            };
            tokio::select! {
                // При одновременном ответе и новом языке предпочитаем
                // новый язык. Drop IPC-future закрывает старое соединение.
                biased;
                changed = receiver.changed() => {
                    if changed.is_err() { return; }
                    continue;
                }
                response = call(request) => {
                    let (result, engine) = response_parts(response);
                    if results.send(Update { id: job.id, result, engine }).is_err() { return; }
                    break;
                }
            }
        }
    }
}

fn response_parts(response: puptr_core::Result<Resp>) -> (Result<String, String>, String) {
    match response {
        Ok(Resp::Ok { text, engine }) => (Ok(text), engine),
        Ok(Resp::Error { message }) => (Err(message), String::new()),
        Ok(_) => (Err("неожиданный ответ демона".into()), String::new()),
        Err(err) => (Err(format!("демон недоступен: {err}")), String::new()),
    }
}

/// Даже готовый ответ мог ждать обработки в UI, пока пользователь выбрал новый язык.
pub fn take_current(pending: &mut Option<u64>, update: Update) -> Option<Update> {
    if *pending != Some(update.id) {
        return None;
    }
    *pending = None;
    Some(update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay_client_toolkit::reexports::calloop::EventLoop;
    use std::{sync::mpsc, time::Duration};

    const TEST_TIMEOUT: Duration = Duration::from_secs(3);

    #[test]
    fn completed_translation_wakes_event_loop_without_wayland_events() {
        let (results, channel) = channel::channel();
        let mut worker = TranslationWorker::spawn_with(results, |_| async {
            Ok(Resp::Ok {
                text: "hello".into(),
                engine: "llm".into(),
            })
        })
        .unwrap();
        let mut event_loop: EventLoop<Option<Update>> = EventLoop::try_new().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, state| {
                if let channel::Event::Msg(update) = event {
                    *state = Some(update);
                }
            })
            .unwrap();
        let id = worker.request("привет".into(), "en".into()).unwrap();
        let mut result = None;
        event_loop
            .dispatch(Some(TEST_TIMEOUT), &mut result)
            .unwrap();
        let result = result.expect("результат должен сам разбудить UI");
        assert_eq!(result.id, id);
        assert_eq!(result.result.unwrap(), "hello");
    }

    struct Cancelled(mpsc::Sender<()>);
    impl Drop for Cancelled {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn new_language_cancels_previous_future_and_does_not_wait_for_it() {
        let (results, channel) = channel::channel();
        let (started_tx, started) = mpsc::channel();
        let (cancelled_tx, cancelled) = mpsc::channel();
        let mut worker = TranslationWorker::spawn_with(results, move |req| {
            let started = started_tx.clone();
            let cancelled = cancelled_tx.clone();
            async move {
                if matches!(req, Req::Translate { ref to, .. } if to == "fr") {
                    let _cancelled = Cancelled(cancelled);
                    started.send(()).unwrap();
                    std::future::pending::<()>().await;
                }
                Ok(Resp::Ok {
                    text: "neu".into(),
                    engine: "llm".into(),
                })
            }
        })
        .unwrap();
        let first = worker.request("text".into(), "fr".into()).unwrap();
        started.recv_timeout(TEST_TIMEOUT).unwrap();
        let latest = worker.request("text".into(), "de".into()).unwrap();
        assert_ne!(first, latest);
        cancelled
            .recv_timeout(TEST_TIMEOUT)
            .expect("предыдущий запрос отменяется");
        let mut event_loop: EventLoop<Option<Update>> = EventLoop::try_new().unwrap();
        event_loop
            .handle()
            .insert_source(channel, |event, _, state| {
                if let channel::Event::Msg(update) = event {
                    *state = Some(update);
                }
            })
            .unwrap();
        let mut result = None;
        event_loop
            .dispatch(Some(TEST_TIMEOUT), &mut result)
            .unwrap();
        let result = result.unwrap();
        assert_eq!(result.id, latest);
        assert_eq!(result.result.unwrap(), "neu");
    }

    #[test]
    fn dropping_popup_worker_cancels_pending_request() {
        let (results, _channel) = channel::channel();
        let (started_tx, started) = mpsc::channel();
        let (cancelled_tx, cancelled) = mpsc::channel();
        let mut worker = TranslationWorker::spawn_with(results, move |_| {
            let started = started_tx.clone();
            let cancelled = cancelled_tx.clone();
            async move {
                let _cancelled = Cancelled(cancelled);
                started.send(()).unwrap();
                std::future::pending::<puptr_core::Result<Resp>>().await
            }
        })
        .unwrap();
        worker.request("text".into(), "fr".into()).unwrap();
        started.recv_timeout(TEST_TIMEOUT).unwrap();
        drop(worker);
        cancelled
            .recv_timeout(TEST_TIMEOUT)
            .expect("закрытие не ждёт сеть");
    }

    #[test]
    fn queued_old_result_cannot_replace_newer_language() {
        let mut pending = Some(2);
        assert!(
            take_current(
                &mut pending,
                Update {
                    id: 1,
                    result: Ok("old".into()),
                    engine: "llm".into(),
                }
            )
            .is_none()
        );
        assert_eq!(pending, Some(2));
        let current = take_current(
            &mut pending,
            Update {
                id: 2,
                result: Ok("new".into()),
                engine: "google".into(),
            },
        )
        .unwrap();
        assert_eq!(current.result.unwrap(), "new");
        assert_eq!(current.engine, "google");
        assert_eq!(pending, None);
    }

    #[test]
    fn daemon_failure_is_not_reported_as_translation_or_engine() {
        let (result, engine) = response_parts(Ok(Resp::Error {
            message: "offline".into(),
        }));
        assert_eq!(result, Err("offline".into()));
        assert!(engine.is_empty());

        let (result, engine) = response_parts(Ok(Resp::Pong {
            version: "test".into(),
        }));
        assert!(result.is_err());
        assert!(engine.is_empty());

        // Успех обязан сохранить фактический движок для шапки облачка.
        let (result, engine) = response_parts(Ok(Resp::Ok {
            text: "готово".into(),
            engine: "mozhi".into(),
        }));
        assert_eq!(result.unwrap(), "готово");
        assert_eq!(engine, "mozhi");
    }
}
