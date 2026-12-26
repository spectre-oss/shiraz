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

/// Operation fixed by the authenticated broker request. A removal never
/// accepts a file descriptor, a path or a guest-supplied consent bit.
pub enum PackageChange {
    Install(File),
    Remove,
}

type InstallHandler = dyn Fn(&Identity, &str, PackageChange) -> Value + Send + Sync;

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
        self.set_package_manager(move |caller, package, request| match request {
            PackageChange::Install(apk) => handler(caller, package, apk),
            PackageChange::Remove => json!({"status":2,"message":"Removal unavailable"}),
        })
    }

    pub fn set_package_manager(
        &self,
        handler: impl Fn(&Identity, &str, PackageChange) -> Value + Send + Sync + 'static,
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
    removal: bool,
) -> Result<OwnedFd> {
    if (removal && (expected.is_empty() || expected == identity.package))
        || (!expected.is_empty() && (!is_valid_java_name(expected) || expected.len() > 1024))
    {
        return Err(BrokerError::InvalidArgument(
            "Invalid expected package".to_owned(),
        ));
    }
    let installer = inner
        .installer
        .get()
        .ok_or_else(|| BrokerError::ServiceUnavailable("No system package installer".to_owned()))?;
    let allowed = if removal {
        inner.registry.can_request_package_removal(
            i64::from(identity.uid),
            &identity.sha256,
            &identity.package,
        )?
    } else {
        inner.registry.can_request_package_install(
            i64::from(identity.uid),
            &identity.sha256,
            &identity.package,
        )?
    };
    if !allowed {
        return Err(BrokerError::Permission(
            "Required package permission not requested".to_owned(),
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
        if request != json!({"op":"commit"}) || files.len() != usize::from(!removal) {
            let _ = write_frame_async(
                &host,
                &json!({"status":4,"message":"Invalid package request"}),
            )
            .await;
            return;
        }
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if removal {
                return handler(&caller, &expected, PackageChange::Remove);
            }
            let apk = File::from(files.remove(0));
            if !apk
                .metadata()
                .is_ok_and(|info| info.is_file() && (1..=1 << 30).contains(&info.len()))
            {
                return json!({"status":4,"message":"Invalid APK descriptor or size"});
            }
            handler(&caller, &expected, PackageChange::Install(apk))
        })
        .await
        .unwrap_or_else(|_| json!({"status":1,"message":"System installation failed"}));
        let _ = write_frame_async(&host, &result).await;
    });
    Ok(client.into())
}
