// SPDX-License-Identifier: GPL-3.0-only
//! Unit and concurrency tests for `shiraz-resources`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use shiraz_resources::{
    NewResourceLease, PlatformTarget, ResourceError, ResourceFilter, ResourceKind,
    ResourceRegistry, ResourceState, backends::StopDispatcher, create_backend, detect_platform,
};

struct RecordingDispatcher {
    stopped: Mutex<Vec<String>>,
}

impl StopDispatcher for RecordingDispatcher {
    fn request_guest_stop(
        &self,
        conn: &shiraz_resources::ResourceConnection,
    ) -> shiraz_resources::Result<()> {
        self.stopped.lock().unwrap().push(conn.id.clone());
        Ok(())
    }
}

#[test]
fn registry_lifecycle_filtering_and_summary() {
    let reg = ResourceRegistry::new();

    let mic = reg
        .register(NewResourceLease {
            kind: ResourceKind::Microphone,
            package: "chat.delta".into(),
            pid: 1001,
            backend: "linux_mobile".into(),
            device: "alsa_input.platform-sound.HiFi__Mic__source".into(),
            state: ResourceState::InUse,
            owner_tag: Some("AudioRecord".into()),
        })
        .unwrap();
    let cam = reg
        .register(NewResourceLease {
            kind: ResourceKind::Camera,
            package: "chat.delta".into(),
            pid: 1001,
            backend: "linux_mobile".into(),
            device: "/dev/video0".into(),
            state: ResourceState::InUse,
            owner_tag: None,
        })
        .unwrap();
    let spk = reg
        .register(NewResourceLease {
            kind: ResourceKind::AudioOutput,
            package: "net.osmand.plus".into(),
            pid: 1002,
            backend: "linux_mobile".into(),
            device: "pipewire:default".into(),
            state: ResourceState::Idle,
            owner_tag: None,
        })
        .unwrap();

    assert_eq!(reg.list(&ResourceFilter::default()).len(), 3);
    assert_eq!(reg.active_connections().len(), 2);

    let delta_mic = reg.list(&ResourceFilter {
        package: Some("chat.delta".into()),
        kind: Some(ResourceKind::Microphone),
        ..Default::default()
    });
    assert_eq!(delta_mic.len(), 1);
    assert_eq!(delta_mic[0].id, mic.id);

    let updated = reg.update_state(&spk.id, ResourceState::InUse).unwrap();
    assert_eq!(updated.state, ResourceState::InUse);
    assert_eq!(reg.active_connections().len(), 3);

    let marked = reg.mark_stopping(&ResourceFilter {
        connection_id: Some(mic.id.clone()),
        ..Default::default()
    });
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].state, ResourceState::Stopping);

    let after_stop = reg.finish_stop(&mic.id, false).unwrap();
    assert_eq!(after_stop.state, ResourceState::Idle);
    assert_eq!(reg.active_connections().len(), 2);

    let summary = reg.summary(&ResourceFilter::default());
    assert_eq!(summary.len(), 3);
    let mic_sum = summary
        .iter()
        .find(|s| s.kind == ResourceKind::Microphone)
        .unwrap();
    assert_eq!(mic_sum.in_use, 0);
    assert_eq!(mic_sum.idle, 1);

    let removed_pid = reg.unregister_by_pid(1001);
    assert_eq!(removed_pid.len(), 2);
    assert!(reg.get(&cam.id).is_none());
    assert_eq!(reg.list(&ResourceFilter::default()).len(), 1);
}

#[test]
fn registry_rejects_invalid_leases_and_unknown_ids() {
    let reg = ResourceRegistry::new();
    let err = reg
        .register(NewResourceLease {
            kind: ResourceKind::Microphone,
            package: "  ".into(),
            pid: 10,
            backend: "linux_mobile".into(),
            device: "default".into(),
            state: ResourceState::InUse,
            owner_tag: None,
        })
        .unwrap_err();
    assert!(matches!(err, ResourceError::InvalidArgument(_)));

    let err_pid = reg
        .register(NewResourceLease {
            kind: ResourceKind::Microphone,
            package: "chat.delta".into(),
            pid: 0,
            backend: "linux_mobile".into(),
            device: "default".into(),
            state: ResourceState::InUse,
            owner_tag: None,
        })
        .unwrap_err();
    assert!(matches!(err_pid, ResourceError::InvalidArgument(_)));

    let missing = reg
        .update_state("res-missing-1", ResourceState::Idle)
        .unwrap_err();
    assert!(matches!(missing, ResourceError::NotFound(_)));
}

#[test]
fn platform_detection_and_backend_factory() {
    let mut env = BTreeMap::new();
    env.insert("SHIRAZ_FORM_FACTOR".into(), "desktop".into());
    #[cfg(target_os = "linux")]
    assert_eq!(detect_platform(&env), PlatformTarget::LinuxDesktop);

    env.insert("SHIRAZ_RESOURCE_BACKEND".into(), "darwin".into());
    assert_eq!(detect_platform(&env), PlatformTarget::Darwin);

    env.insert("SHIRAZ_RESOURCE_BACKEND".into(), "win32".into());
    assert_eq!(detect_platform(&env), PlatformTarget::Win32);

    env.insert("SHIRAZ_RESOURCE_BACKEND".into(), "web".into());
    assert_eq!(detect_platform(&env), PlatformTarget::Web);

    for target in [
        PlatformTarget::LinuxMobile,
        PlatformTarget::LinuxDesktop,
        PlatformTarget::Darwin,
        PlatformTarget::Win32,
        PlatformTarget::Web,
    ] {
        let backend = create_backend(target);
        assert_eq!(backend.platform(), target);
        assert_eq!(backend.backend_name(), target.as_str());
        assert!(backend.capabilities().supports(ResourceKind::Microphone));
        assert!(backend.capabilities().supports(ResourceKind::Camera));
        assert!(backend.capabilities().supports(ResourceKind::AudioOutput));
    }

    let dispatcher = RecordingDispatcher {
        stopped: Mutex::new(Vec::new()),
    };
    let mobile = create_backend(PlatformTarget::LinuxMobile);
    let reg = ResourceRegistry::new();
    let conn = reg
        .register(NewResourceLease {
            kind: ResourceKind::Microphone,
            package: "chat.delta".into(),
            pid: 55,
            backend: mobile.backend_name().into(),
            device: "default".into(),
            state: ResourceState::InUse,
            owner_tag: None,
        })
        .unwrap();
    mobile.stop_connection(&conn, &dispatcher).unwrap();
    assert_eq!(dispatcher.stopped.lock().unwrap().as_slice(), &[conn.id]);
}

#[test]
fn concurrent_registry_updates_remain_consistent() {
    let reg = Arc::new(ResourceRegistry::new());
    let mut handles = Vec::new();
    for tid in 0..8u32 {
        let r = Arc::clone(&reg);
        handles.push(std::thread::spawn(move || {
            let mut ids = Vec::new();
            for i in 0..25 {
                let conn = r
                    .register(NewResourceLease {
                        kind: ResourceKind::Microphone,
                        package: format!("org.test.p{tid}"),
                        pid: 2000 + tid,
                        backend: "linux_mobile".into(),
                        device: format!("dev-{i}"),
                        state: ResourceState::InUse,
                        owner_tag: None,
                    })
                    .unwrap();
                r.update_state(&conn.id, ResourceState::Idle).unwrap();
                r.update_state(&conn.id, ResourceState::InUse).unwrap();
                ids.push(conn.id);
            }
            for id in ids {
                assert!(r.unregister(&id).is_some());
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert!(reg.list(&ResourceFilter::default()).is_empty());
}
