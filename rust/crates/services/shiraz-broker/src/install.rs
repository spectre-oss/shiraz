// SPDX-License-Identifier: GPL-3.0-only
//! Single-use package installation connections. A guest may submit an APK
//! descriptor, but never a host path, an installer identity or a consent bit.

#![forbid(unsafe_code)]

use std::fs::File;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_types::is_valid_java_name;
use tokio::sync::Semaphore;

use crate::ipc::{
    Identity, into_tokio_stream, read_packet_async, socketpair_cloexec, write_frame_async,
};
use crate::server::{BrokerInner, ServiceBroker};
use crate::{BrokerError, Result};

type InstallHandler = dyn Fn(&Identity, &str, File) -> Value + Send + Sync;

pub(crate) struct Installer {
    handler: Arc<InstallHandler>,
    slot: Arc<Semaphore>,
}

impl ServiceBroker {
    /// Set only by a host with a confirmation UI and a verified package registry.
    pub fn set_package_installer(
        &self,
        handler: impl Fn(&Identity, &str, File) -> Value + Send + Sync + 'static,
    ) -> Result<()> {
        self.inner
            .installer
            .set(Installer {
                handler: Arc::new(handler),
                slot: Arc::new(Semaphore::new(1)),
            })
            .map_err(|_| BrokerError::InvalidArgument("Installer already registered".to_owned()))
    }
}

pub(crate) fn open(
    inner: &Arc<BrokerInner>,
    identity: &Identity,
    expected: &str,
) -> Result<OwnedFd> {
    if !expected.is_empty() && (!is_valid_java_name(expected) || expected.len() > 1024) {
        return Err(BrokerError::InvalidArgument(
            "Invalid expected package".to_owned(),
        ));
    }
    let installer = inner
        .installer
        .get()
        .ok_or_else(|| BrokerError::ServiceUnavailable("No system package installer".to_owned()))?;
    if !inner.registry.can_request_package_install(
        i64::from(identity.uid),
        &identity.sha256,
        &identity.package,
    )? {
        return Err(BrokerError::Permission(
            "Install permission not requested".to_owned(),
        ));
    }
    let permit = Arc::clone(&installer.slot)
        .try_acquire_owned()
        .map_err(|_| BrokerError::Capacity("System installer busy".to_owned()))?;
    let (client, host) = socketpair_cloexec()?;
    let host = into_tokio_stream(host)?;
    let handler = Arc::clone(&installer.handler);
    let caller = identity.clone();
    let expected = expected.to_owned();
    inner.handle.spawn(async move {
        // Keep the normal broker channel available for lifecycle and UI events.
        let Ok((request, mut files)) =
            read_packet_async(&host, Some(Duration::from_secs(5)), 1).await
        else {
            return;
        };
        if request != json!({"op":"commit"}) || files.len() != 1 {
            let _ =
                write_frame_async(&host, &json!({"status":4,"message":"Expected one APK"})).await;
            return;
        }
        let apk = File::from(files.remove(0));
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if !apk
                .metadata()
                .is_ok_and(|info| info.is_file() && (1..=1 << 30).contains(&info.len()))
            {
                return json!({"status":4,"message":"Invalid APK descriptor or size"});
            }
            handler(&caller, &expected, apk)
        })
        .await
        .unwrap_or_else(|_| json!({"status":1,"message":"System installation failed"}));
        let _ = write_frame_async(&host, &result).await;
    });
    Ok(client.into())
}
