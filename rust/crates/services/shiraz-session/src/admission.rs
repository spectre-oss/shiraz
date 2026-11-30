// SPDX-License-Identifier: GPL-3.0-only
//! Foreground admission serialization against standalone persisted job ownership
//! (`src/shiraz/foreground_admission.py`).

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use shiraz_broker::ServiceBroker;

use crate::error::Result;

/// Handle representing an active job dispatch that may need foreground preemption.
pub trait AdmissionJobDispatch: Send + Sync {
    fn package(&self) -> &str;
    fn apk_sha256(&self) -> &str;
    fn process_name(&self) -> String;
    fn stop_for_foreground(&self);
    fn drain(&self, timeout: Duration) -> Result<()>;
}

/// Abstract broker interface for testable `foreground_admission::reserve` parity.
pub trait AdmissionBroker {
    fn acquire_reservation(
        &self,
        package: &str,
        sha256: &str,
        process: &str,
    ) -> Result<(u64, Vec<Arc<dyn AdmissionJobDispatch>>)>;

    fn release_reservation(&self, package: &str, sha256: &str, process: &str, token: u64);
}

struct ReservationGuard<'a, B: AdmissionBroker> {
    broker: &'a B,
    package: String,
    sha256: String,
    process: String,
    token: u64,
}

impl<B: AdmissionBroker> Drop for ReservationGuard<'_, B> {
    fn drop(&mut self) {
        self.broker
            .release_reservation(&self.package, &self.sha256, &self.process, self.token);
    }
}

/// Reserves foreground admission against `broker`, stops conflicting job dispatches outside
/// the broker lock, drains them up to `timeout`, executes `action`, and always releases the
/// reservation token (`foreground_admission.py:8-38`).
pub fn reserve_with<B, F, T>(
    broker: &B,
    package: &str,
    sha256: &str,
    process: &str,
    timeout: Duration,
    action: F,
) -> Result<T>
where
    B: AdmissionBroker,
    F: FnOnce() -> Result<T>,
{
    let (token, running) = broker.acquire_reservation(package, sha256, process)?;
    let _guard = ReservationGuard {
        broker,
        package: package.to_owned(),
        sha256: sha256.to_owned(),
        process: process.to_owned(),
        token,
    };

    let deadline = Instant::now() + timeout;
    for dispatch in running {
        dispatch.stop_for_foreground();
        let remaining = deadline.saturating_duration_since(Instant::now());
        dispatch.drain(remaining)?;
    }
    action()
}

/// Async reservation delegating directly to `shiraz_broker::ServiceBroker::reserve_foreground_admission`.
pub async fn reserve_broker<F, Fut, T>(
    broker: &ServiceBroker,
    package: &str,
    sha256: &str,
    process: &str,
    timeout: Duration,
    action: F,
) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = std::result::Result<T, shiraz_broker::BrokerError>>,
{
    let res = broker
        .reserve_foreground_admission(package, sha256, process, timeout, action)
        .await?;
    Ok(res)
}
