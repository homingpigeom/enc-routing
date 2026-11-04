//! Per-request log scoping, and the logger both binaries install.

use std::cell::Cell;
use std::io::Write;

thread_local! {
    static REQUEST_ID: Cell<Option<u64>> = const { Cell::new(None) };
}

tokio::task_local! {
    static ASYNC_REQUEST_ID: u64;
}

pub struct RequestLogScope {
    previous: Option<u64>,
}

/// Tags every log line on this thread with `id` until the guard drops. Used
/// around blocking planner work.
pub fn request_scope(id: u64) -> RequestLogScope {
    let previous = REQUEST_ID.with(|slot| {
        let previous = slot.get();
        slot.set(Some(id));
        previous
    });
    RequestLogScope { previous }
}

/// Tags every log line emitted while `future` runs with `id`. Used around the
/// async part of a request.
pub async fn async_request_scope<F: Future>(id: u64, future: F) -> F::Output {
    ASYNC_REQUEST_ID.scope(id, future).await
}

pub fn current_request_id() -> Option<u64> {
    ASYNC_REQUEST_ID
        .try_with(|id| *id)
        .ok()
        .or_else(|| REQUEST_ID.with(Cell::get))
}

impl Drop for RequestLogScope {
    fn drop(&mut self) {
        REQUEST_ID.with(|slot| slot.set(self.previous));
    }
}

/// Installs the crate's logger. Lines carry a `[route-N]` tag whenever they are
/// emitted inside a request scope, so the CLI and the server format alike.
///
/// `sqlx::query` logs every statement with its full SQL at DEBUG, which buries
/// this crate's own output under query dumps. It is capped at WARN unless
/// `RUST_LOG` names `sqlx` explicitly, so asking for SQL still works.
pub fn init_logger() {
    let sqlx_requested = std::env::var("RUST_LOG").is_ok_and(|value| value.contains("sqlx"));
    let default = if sqlx_requested {
        "info"
    } else {
        "info,sqlx::query=warn"
    };
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default));
    if !sqlx_requested {
        builder.filter_module("sqlx::query", log::LevelFilter::Warn);
    }
    builder
        .format(|buf, record| {
            let timestamp = buf.timestamp_millis();
            let level = record.level();
            let level_style = buf.default_level_style(level);
            match current_request_id() {
                Some(request_id) => writeln!(
                    buf,
                    "{timestamp} {level_style}{level:<5}{level_style:#} [route-{request_id}] {}: {}",
                    record.target(),
                    record.args(),
                ),
                None => writeln!(
                    buf,
                    "{timestamp} {level_style}{level:<5}{level_style:#} {}: {}",
                    record.target(),
                    record.args(),
                ),
            }
        })
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_sets_and_restores_the_request_id() {
        assert_eq!(current_request_id(), None);

        let outer = request_scope(7);
        assert_eq!(current_request_id(), Some(7));
        {
            let _inner = request_scope(11);
            assert_eq!(current_request_id(), Some(11));
        }
        assert_eq!(current_request_id(), Some(7));

        drop(outer);
        assert_eq!(current_request_id(), None);
    }

    #[tokio::test]
    async fn an_async_scope_tags_its_future() {
        assert_eq!(current_request_id(), None);
        let seen = async_request_scope(42, async { current_request_id() }).await;
        assert_eq!(seen, Some(42));
        assert_eq!(current_request_id(), None);
    }
}
