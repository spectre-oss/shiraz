// SPDX-License-Identifier: GPL-3.0-only
//! Application and registry metadata property generation (`src/shiraz/runtime.py:451-772`, `wasm32`-safe).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek};

use shiraz_types::is_valid_java_name;
use shiraz_wire::properties::properties_text;

use crate::dex::ApkReport;
use crate::error::{ApkError, Result};
use crate::manifest::{IntentFilter, Manifest, MetaDataEntry};
use crate::manifest_flags::normalize_manifest_flags_from_reader;

pub const REGISTRY_METADATA_VERSION: &str = "2";

fn insert_opt(map: &mut BTreeMap<String, Option<String>>, key: String, val: Option<String>) {
    map.insert(key, val);
}

fn insert_str(map: &mut BTreeMap<String, Option<String>>, key: String, val: impl Into<String>) {
    map.insert(key, Some(val.into()));
}

fn emit_metadata(
    values: &mut BTreeMap<String, Option<String>>,
    prefix: &str,
    entries: &[MetaDataEntry],
    err_label: &str,
) -> Result<()> {
    if entries.len() > 128 {
        return Err(ApkError::Format(err_label.to_owned()));
    }
    insert_str(
        values,
        format!("{prefix}metadata.count"),
        entries.len().to_string(),
    );
    for (idx, item) in entries.iter().enumerate() {
        let base = format!("{prefix}metadata.{idx}.");
        insert_str(values, format!("{base}name"), item.name.clone());
        insert_opt(
            values,
            format!("{base}name_resource"),
            item.name_resource.map(|v| v.to_string()),
        );
        insert_str(values, format!("{base}kind"), item.kind.clone());
        insert_opt(
            values,
            format!("{base}value"),
            item.value.to_opt_prop_string(),
        );
    }
    Ok(())
}

fn emit_filters(
    values: &mut BTreeMap<String, Option<String>>,
    base: &str,
    filters: &[IntentFilter],
) -> Result<()> {
    if filters.len() > 128 {
        return Err(ApkError::Format("Activity filter limit".to_owned()));
    }
    insert_str(
        values,
        format!("{base}filter.count"),
        filters.len().to_string(),
    );
    for (number, filter) in filters.iter().enumerate() {
        let prefix = format!("{base}filter.{number}.");
        insert_str(values, format!("{prefix}priority"), filter.priority.clone());
        insert_str(
            values,
            format!("{prefix}unsupported"),
            if filter.unsupported_data {
                "true"
            } else {
                "false"
            },
        );
        for (kind, list) in [
            ("action", &filter.action),
            ("category", &filter.category),
            ("scheme", &filter.scheme),
            ("mime", &filter.mime),
        ] {
            if list.len() > 128 || list.iter().any(|e| e.chars().count() > 4096) {
                return Err(ApkError::Format("Activity filter entry limit".to_owned()));
            }
            insert_str(
                values,
                format!("{prefix}{kind}.count"),
                list.len().to_string(),
            );
            for (idx, entry) in list.iter().enumerate() {
                insert_str(values, format!("{prefix}{kind}.{idx}"), entry.clone());
            }
        }
    }
    Ok(())
}

/// Build the full `application_metadata` dictionary from a normalized `Manifest` (`wasm32`-safe).
pub fn application_metadata(
    manifest: &Manifest,
    source_dir: &str,
    data_dir: &str,
) -> Result<BTreeMap<String, Option<String>>> {
    let mut values: BTreeMap<String, Option<String>> = BTreeMap::new();

    let version_code = manifest
        .version_code
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("0");
    let version_code_major = manifest
        .version_code_major
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("0");
    let min_sdk = manifest
        .min_sdk
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("1");
    let target_sdk = manifest
        .target_sdk
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(min_sdk);

    insert_str(&mut values, "package".to_owned(), manifest.package.clone());
    insert_opt(
        &mut values,
        "applicationClass".to_owned(),
        manifest.application_class.clone(),
    );
    insert_opt(
        &mut values,
        "versionName".to_owned(),
        manifest.version_name.clone(),
    );
    insert_str(&mut values, "versionCode".to_owned(), version_code);
    insert_str(
        &mut values,
        "versionCodeMajor".to_owned(),
        version_code_major,
    );
    insert_opt(
        &mut values,
        "sharedUserId".to_owned(),
        manifest.shared_user_id.clone(),
    );
    insert_str(
        &mut values,
        "sharedUserLabel".to_owned(),
        manifest.shared_user_label.to_string(),
    );
    insert_str(
        &mut values,
        "baseRevisionCode".to_owned(),
        manifest.revision_code.to_string(),
    );
    insert_str(
        &mut values,
        "installLocation".to_owned(),
        manifest.install_location.to_string(),
    );
    insert_str(&mut values, "minSdk".to_owned(), min_sdk);
    insert_str(&mut values, "targetSdk".to_owned(), target_sdk);
    insert_str(
        &mut values,
        "theme".to_owned(),
        manifest.application_theme.to_string(),
    );
    insert_opt(
        &mut values,
        "labelRes".to_owned(),
        manifest.application_label_resource.map(|v| v.to_string()),
    );
    insert_opt(
        &mut values,
        "versionNameRes".to_owned(),
        manifest.version_name_resource.map(|v| v.to_string()),
    );
    insert_str(
        &mut values,
        "icon".to_owned(),
        manifest.application_icon.to_string(),
    );
    insert_str(
        &mut values,
        "logo".to_owned(),
        manifest.application_logo.to_string(),
    );
    insert_str(
        &mut values,
        "banner".to_owned(),
        manifest.application_banner.to_string(),
    );
    insert_str(&mut values, "sourceDir".to_owned(), source_dir);
    insert_str(&mut values, "dataDir".to_owned(), data_dir);
    insert_opt(
        &mut values,
        "label".to_owned(),
        manifest.application_label.clone(),
    );
    insert_opt(
        &mut values,
        "enabled".to_owned(),
        manifest.application_enabled.clone(),
    );
    insert_opt(
        &mut values,
        "debuggable".to_owned(),
        manifest.application_debuggable.clone(),
    );
    insert_opt(
        &mut values,
        "hasCode".to_owned(),
        manifest.application_has_code.clone(),
    );
    insert_opt(
        &mut values,
        "usesCleartextTraffic".to_owned(),
        manifest.application_uses_cleartext_traffic.clone(),
    );
    insert_opt(
        &mut values,
        "networkSecurityConfig".to_owned(),
        manifest.application_network_security_config.clone(),
    );

    if let Some(ref app_info) = manifest.application_info.app {
        if !app_info.profileable.is_empty() {
            // Android 12L intersects enabled and unions shell across declarations.
            // Neither bit grants a debugger access to the host process.
            let enabled = app_info
                .profileable
                .iter()
                .all(|p| matches!(p.enabled.as_deref(), None | Some("true" | "1")));
            let shell = app_info
                .profileable
                .iter()
                .any(|p| matches!(p.shell.as_deref(), Some("true" | "1")));
            insert_str(
                &mut values,
                "applicationInfo.profileable".into(),
                enabled.to_string(),
            );
            insert_str(
                &mut values,
                "applicationInfo.profileableByShell".into(),
                (enabled && shell).to_string(),
            );
        }
        insert_opt(
            &mut values,
            "applicationInfo.backupAgent".to_owned(),
            app_info.backup_agent.clone(),
        );
        insert_opt(
            &mut values,
            "applicationInfo.manageSpaceActivity".to_owned(),
            app_info.manage_space_activity.clone(),
        );
        insert_opt(
            &mut values,
            "applicationInfo.appComponentFactory".to_owned(),
            app_info.app_component_factory.clone(),
        );
        insert_opt(
            &mut values,
            "applicationInfo.permission".to_owned(),
            app_info.permission.clone(),
        );
        insert_str(
            &mut values,
            "applicationInfo.processName".to_owned(),
            app_info.process_name.clone(),
        );
        insert_str(
            &mut values,
            "applicationInfo.taskAffinity".to_owned(),
            app_info.task_affinity.clone(),
        );
        insert_str(
            &mut values,
            "applicationInfo.descriptionRes".to_owned(),
            app_info.description_res.to_string(),
        );
        insert_str(
            &mut values,
            "applicationInfo.uiOptions".to_owned(),
            app_info.ui_options.to_string(),
        );
        insert_str(
            &mut values,
            "applicationInfo.category".to_owned(),
            app_info.category.to_string(),
        );
    } else {
        for field in [
            "backupAgent",
            "manageSpaceActivity",
            "appComponentFactory",
            "permission",
            "processName",
            "taskAffinity",
            "descriptionRes",
            "uiOptions",
            "category",
        ] {
            insert_opt(&mut values, format!("applicationInfo.{field}"), None);
        }
    }
    insert_str(
        &mut values,
        "applicationInfo.requiresSmallestWidthDp".to_owned(),
        manifest
            .application_info
            .requires_smallest_width_dp
            .to_string(),
    );
    insert_str(
        &mut values,
        "applicationInfo.compatibleWidthLimitDp".to_owned(),
        manifest
            .application_info
            .compatible_width_limit_dp
            .to_string(),
    );
    insert_str(
        &mut values,
        "applicationInfo.largestWidthLimitDp".to_owned(),
        manifest.application_info.largest_width_limit_dp.to_string(),
    );
    insert_str(
        &mut values,
        "applicationInfo.targetSandboxVersion".to_owned(),
        manifest.application_info.target_sandbox_version.to_string(),
    );
    insert_str(
        &mut values,
        "applicationInfo.compileSdkVersion".to_owned(),
        manifest.application_info.compile_sdk_version.to_string(),
    );
    insert_opt(
        &mut values,
        "applicationInfo.compileSdkVersionCodename".to_owned(),
        manifest
            .application_info
            .compile_sdk_version_codename
            .clone(),
    );

    emit_metadata(
        &mut values,
        "application.",
        &manifest.application_metadata,
        "Application metadata limit",
    )?;

    if manifest.permissions.len() > 1024 {
        return Err(ApkError::Format("Permission declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "permission.count".to_owned(),
        manifest.permissions.len().to_string(),
    );
    for (idx, perm) in manifest.permissions.iter().enumerate() {
        insert_str(&mut values, format!("permission.{idx}"), perm.clone());
    }

    if manifest.defined_permissions.len() > 1024 {
        return Err(ApkError::Format("Defined permission limit".to_owned()));
    }
    insert_str(
        &mut values,
        "definedPermission.count".to_owned(),
        manifest.defined_permissions.len().to_string(),
    );
    for (idx, perm) in manifest.defined_permissions.iter().enumerate() {
        insert_opt(
            &mut values,
            format!("definedPermission.{idx}.name"),
            perm.name.clone(),
        );
        insert_str(
            &mut values,
            format!("definedPermission.{idx}.protection"),
            perm.protection.to_string(),
        );
    }

    let pkg_dot = format!("{}.", manifest.package);
    let perm_set: BTreeSet<&str> = manifest.permissions.iter().map(String::as_str).collect();
    let own: Vec<String> = manifest
        .defined_permissions
        .iter()
        .filter_map(|item| {
            let name = item.name.as_deref()?;
            if name.starts_with(&pkg_dot) && perm_set.contains(name) && (item.protection & 15) == 2
            {
                Some(name.to_owned())
            } else {
                None
            }
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    insert_str(
        &mut values,
        "ownSignaturePermission.count".to_owned(),
        own.len().to_string(),
    );
    for (idx, perm) in own.into_iter().enumerate() {
        insert_str(&mut values, format!("ownSignaturePermission.{idx}"), perm);
    }

    if manifest.launcher_activities.len() > 256 {
        return Err(ApkError::Format("Launcher declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "launcher.count".to_owned(),
        manifest.launcher_activities.len().to_string(),
    );
    for (idx, launcher) in manifest.launcher_activities.iter().enumerate() {
        insert_opt(
            &mut values,
            format!("launcher.{idx}.target"),
            launcher.target.clone(),
        );
        let name_or_target = launcher
            .name
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| launcher.target.clone());
        insert_opt(&mut values, format!("launcher.{idx}.name"), name_or_target);
    }

    if manifest.activity_aliases.len() > 256 {
        return Err(ApkError::Format(
            "Activity alias declaration limit".to_owned(),
        ));
    }
    insert_str(
        &mut values,
        "alias.count".to_owned(),
        manifest.activity_aliases.len().to_string(),
    );
    for (idx, alias) in manifest.activity_aliases.iter().enumerate() {
        insert_str(&mut values, format!("alias.{idx}.name"), alias.name.clone());
        insert_str(
            &mut values,
            format!("alias.{idx}.target"),
            alias.target.clone(),
        );
        insert_opt(
            &mut values,
            format!("alias.{idx}.enabled"),
            alias.enabled.clone(),
        );
        insert_str(
            &mut values,
            format!("alias.{idx}.exported"),
            alias.exported.clone(),
        );
        insert_opt(
            &mut values,
            format!("alias.{idx}.permission"),
            alias.permission.clone(),
        );
        emit_filters(&mut values, &format!("alias.{idx}."), &alias.filters)?;
    }

    if manifest.activities.len() > crate::manifest::MAX_ACTIVITIES {
        return Err(ApkError::Format("Activity declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "activity.count".to_owned(),
        manifest.activities.len().to_string(),
    );
    for (idx, act) in manifest.activities.iter().enumerate() {
        let p = format!("activity.{idx}.");
        insert_str(&mut values, format!("{p}name"), act.name.clone());
        insert_str(&mut values, format!("{p}theme"), act.theme.to_string());
        insert_str(
            &mut values,
            format!("{p}config_changes"),
            act.config_changes.to_string(),
        );
        insert_str(
            &mut values,
            format!("{p}screen_orientation"),
            act.screen_orientation.to_string(),
        );
        insert_str(
            &mut values,
            format!("{p}launch_mode"),
            act.launch_mode.to_string(),
        );
        insert_opt(&mut values, format!("{p}enabled"), act.enabled.clone());
        insert_opt(
            &mut values,
            format!("{p}enabledRes"),
            act.enabled_res.map(|v| v.to_string()),
        );
        insert_str(&mut values, format!("{p}exported"), act.exported.clone());
        insert_opt(
            &mut values,
            format!("{p}exportedRes"),
            act.exported_res.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("{p}directBootAware"),
            act.direct_boot_aware.clone(),
        );
        insert_str(&mut values, format!("{p}process"), act.process.clone());
        insert_opt(
            &mut values,
            format!("{p}permission"),
            act.permission.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}parentActivityName"),
            act.parent_activity_name.clone(),
        );
        insert_opt(&mut values, format!("{p}label"), act.label.clone());
        insert_opt(
            &mut values,
            format!("{p}labelRes"),
            act.label_res.map(|v| v.to_string()),
        );
        emit_filters(&mut values, &p, &act.filters)?;
        emit_metadata(&mut values, &p, &act.metadata, "Activity metadata limit")?;
    }

    if manifest.receivers.len() > 256 {
        return Err(ApkError::Format("Receiver declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "receiver.count".to_owned(),
        manifest.receivers.len().to_string(),
    );
    for (idx, recv) in manifest.receivers.iter().enumerate() {
        let p = format!("receiver.{idx}.");
        insert_str(&mut values, format!("{p}name"), recv.name.clone());
        insert_opt(&mut values, format!("{p}enabled"), recv.enabled.clone());
        insert_opt(
            &mut values,
            format!("{p}enabledRes"),
            recv.enabled_res.map(|v| v.to_string()),
        );
        insert_opt(&mut values, format!("{p}exported"), recv.exported.clone());
        insert_opt(
            &mut values,
            format!("{p}exportedRes"),
            recv.exported_res.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("{p}permission"),
            recv.permission.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}directBootAware"),
            recv.direct_boot_aware.clone(),
        );
        insert_str(&mut values, format!("{p}process"), recv.process.clone());
        emit_filters(&mut values, &p, &recv.filters)?;
        emit_metadata(&mut values, &p, &recv.metadata, "Receiver metadata limit")?;
    }

    if manifest.features.len() > 256 {
        return Err(ApkError::Format(
            "Package declaration limit: feature".to_owned(),
        ));
    }
    insert_str(
        &mut values,
        "feature.count".to_owned(),
        manifest.features.len().to_string(),
    );
    for (idx, feat) in manifest.features.iter().enumerate() {
        insert_opt(
            &mut values,
            format!("feature.{idx}.name"),
            feat.name.clone(),
        );
        insert_str(
            &mut values,
            format!("feature.{idx}.version"),
            feat.version.to_string(),
        );
        insert_str(
            &mut values,
            format!("feature.{idx}.reqGlEsVersion"),
            feat.req_gl_es_version.to_string(),
        );
        insert_str(
            &mut values,
            format!("feature.{idx}.flags"),
            feat.flags.to_string(),
        );
    }

    if manifest.configurations.len() > 256 {
        return Err(ApkError::Format(
            "Package declaration limit: configuration".to_owned(),
        ));
    }
    insert_str(
        &mut values,
        "configuration.count".to_owned(),
        manifest.configurations.len().to_string(),
    );
    for (idx, cfg) in manifest.configurations.iter().enumerate() {
        insert_opt(
            &mut values,
            format!("configuration.{idx}.reqTouchScreen"),
            cfg.req_touch_screen.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("configuration.{idx}.reqKeyboardType"),
            cfg.req_keyboard_type.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("configuration.{idx}.reqNavigation"),
            cfg.req_navigation.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("configuration.{idx}.reqInputFeatures"),
            cfg.req_input_features.map(|v| v.to_string()),
        );
        insert_str(
            &mut values,
            format!("configuration.{idx}.reqGlEsVersion"),
            cfg.req_gl_es_version.to_string(),
        );
    }

    let grouped_total: usize = manifest.feature_groups.iter().map(Vec::len).sum();
    if manifest.feature_groups.len() > 64 || grouped_total > 256 {
        return Err(ApkError::Format("Feature group limit".to_owned()));
    }
    insert_str(
        &mut values,
        "featureGroup.count".to_owned(),
        manifest.feature_groups.len().to_string(),
    );
    for (idx, group) in manifest.feature_groups.iter().enumerate() {
        if group.len() > 256 {
            return Err(ApkError::Format(format!(
                "Package declaration limit: featureGroup.{idx}"
            )));
        }
        insert_str(
            &mut values,
            format!("featureGroup.{idx}.count"),
            group.len().to_string(),
        );
        for (j, feat) in group.iter().enumerate() {
            insert_opt(
                &mut values,
                format!("featureGroup.{idx}.{j}.name"),
                feat.name.clone(),
            );
            insert_str(
                &mut values,
                format!("featureGroup.{idx}.{j}.version"),
                feat.version.to_string(),
            );
            insert_str(
                &mut values,
                format!("featureGroup.{idx}.{j}.reqGlEsVersion"),
                feat.req_gl_es_version.to_string(),
            );
            insert_str(
                &mut values,
                format!("featureGroup.{idx}.{j}.flags"),
                feat.flags.to_string(),
            );
        }
    }

    if manifest.instrumentation.len() > 256 {
        return Err(ApkError::Format(
            "Instrumentation declaration limit".to_owned(),
        ));
    }
    insert_str(
        &mut values,
        "instrumentation.count".to_owned(),
        manifest.instrumentation.len().to_string(),
    );
    for (idx, inst) in manifest.instrumentation.iter().enumerate() {
        let p = format!("instrumentation.{idx}.");
        insert_str(&mut values, format!("{p}name"), inst.name.clone());
        insert_str(
            &mut values,
            format!("{p}targetPackage"),
            inst.target_package.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}targetProcesses"),
            inst.target_processes.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}handleProfiling"),
            inst.handle_profiling.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}functionalTest"),
            inst.functional_test.clone(),
        );
        insert_opt(&mut values, format!("{p}label"), inst.label.clone());
        insert_str(
            &mut values,
            format!("{p}labelRes"),
            inst.label_res.to_string(),
        );
        insert_str(
            &mut values,
            format!("{p}iconRes"),
            inst.icon_res.to_string(),
        );
        insert_str(
            &mut values,
            format!("{p}logoRes"),
            inst.logo_res.to_string(),
        );
        insert_str(
            &mut values,
            format!("{p}bannerRes"),
            inst.banner_res.to_string(),
        );
        emit_metadata(
            &mut values,
            &p,
            &inst.metadata,
            "Instrumentation metadata limit",
        )?;
    }

    if manifest.services.len() > 512 {
        return Err(ApkError::Format("Service declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "service.count".to_owned(),
        manifest.services.len().to_string(),
    );
    for (idx, svc) in manifest.services.iter().enumerate() {
        let p = format!("service.{idx}.");
        insert_str(&mut values, format!("{p}name"), svc.name.clone());
        insert_opt(&mut values, format!("{p}enabled"), svc.enabled.clone());
        insert_opt(
            &mut values,
            format!("{p}enabledRes"),
            svc.enabled_res.map(|v| v.to_string()),
        );
        insert_opt(
            &mut values,
            format!("{p}exportedRes"),
            svc.exported_res.map(|v| v.to_string()),
        );
        insert_str(&mut values, format!("{p}process"), svc.process.clone());
        insert_opt(&mut values, format!("{p}isolated"), svc.isolated.clone());
        insert_str(&mut values, format!("{p}exported"), svc.exported.clone());
        insert_opt(
            &mut values,
            format!("{p}permission"),
            svc.permission.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}directBootAware"),
            svc.direct_boot_aware.clone(),
        );
        insert_str(
            &mut values,
            format!("{p}foregroundServiceType"),
            svc.foreground_service_type.to_string(),
        );
        insert_opt(
            &mut values,
            format!("{p}stopWithTask"),
            svc.stop_with_task.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}externalService"),
            svc.external_service.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}singleUser"),
            svc.single_user.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}useAppZygote"),
            svc.use_app_zygote.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}allowSharedIsolatedProcess"),
            svc.allow_shared_isolated_process.clone(),
        );
        emit_filters(&mut values, &p, &svc.filters)?;
        emit_metadata(&mut values, &p, &svc.metadata, "Service metadata limit")?;
    }

    if manifest.providers.len() > 256 {
        return Err(ApkError::Format("Provider declaration limit".to_owned()));
    }
    insert_str(
        &mut values,
        "provider.count".to_owned(),
        manifest.providers.len().to_string(),
    );
    for (idx, prov) in manifest.providers.iter().enumerate() {
        let p = format!("provider.{idx}.");
        emit_filters(&mut values, &p, &prov.filters)?;
        insert_str(&mut values, format!("{p}name"), prov.name.clone());
        insert_opt(
            &mut values,
            format!("{p}authorities"),
            prov.authorities.clone(),
        );
        insert_opt(&mut values, format!("{p}enabled"), prov.enabled.clone());
        insert_opt(&mut values, format!("{p}exported"), prov.exported.clone());
        insert_opt(
            &mut values,
            format!("{p}grantUriPermissions"),
            prov.grant_uri_permissions.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}multiprocess"),
            prov.multiprocess.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}initOrder"),
            prov.init_order.clone(),
        );
        insert_str(&mut values, format!("{p}process"), prov.process.clone());
        insert_opt(
            &mut values,
            format!("{p}readPermission"),
            prov.read_permission.clone(),
        );
        insert_opt(
            &mut values,
            format!("{p}writePermission"),
            prov.write_permission.clone(),
        );
        emit_metadata(&mut values, &p, &prov.metadata, "Provider metadata limit")?;
    }

    Ok(values)
}

/// Normalize manifest flags from `reader` and emit `application_metadata` (`wasm32`-safe).
pub fn application_metadata_from_reader<R: Read + Seek>(
    reader: &mut R,
    manifest: &Manifest,
    source_dir: &str,
    data_dir: &str,
) -> Result<BTreeMap<String, Option<String>>> {
    let normalized = normalize_manifest_flags_from_reader(reader, manifest)?;
    application_metadata(&normalized, source_dir, data_dir)
}

/// Normalize manifest flags from a host APK file and emit `application_metadata`.
#[cfg(not(target_arch = "wasm32"))]
pub fn application_metadata_for_apk(
    apk_path: &std::path::Path,
    manifest: &Manifest,
    data_dir: &std::path::Path,
) -> Result<BTreeMap<String, Option<String>>> {
    let normalized = crate::manifest_flags::normalize_manifest_flags(apk_path, manifest)?;
    application_metadata(
        &normalized,
        &apk_path.to_string_lossy(),
        &data_dir.to_string_lossy(),
    )
}

/// Format metadata map as sorted Java `.properties` text via `shiraz_wire::properties`.
pub fn application_metadata_properties(values: &BTreeMap<String, Option<String>>) -> String {
    properties_text(values)
}

/// Build `registry_metadata` from a normalized `Manifest` + `ApkReport` (`wasm32`-safe).
pub fn registry_metadata(
    source_dir: &str,
    data_dir: &str,
    report: &ApkReport,
    installer: Option<&str>,
    resolved_label: Option<&str>,
) -> Result<BTreeMap<String, Option<String>>> {
    let manifest = &report.manifest;
    let package = manifest.package.as_str();
    let first_launcher = manifest.launcher_activities.first();
    let activity = first_launcher
        .and_then(|l| l.target.as_deref())
        .filter(|s| !s.is_empty());

    if !is_valid_java_name(package) || activity.is_some_and(|a| !is_valid_java_name(a)) {
        return Err(ApkError::Format(
            "Invalid package or launcher class name".to_owned(),
        ));
    }

    let mut facts = application_metadata(manifest, source_dir, data_dir)?;
    let component = first_launcher.and_then(|l| {
        l.name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(l.target.as_deref().filter(|s| !s.is_empty()))
    });
    if let Some(comp) = component
        && !is_valid_java_name(comp)
    {
        return Err(ApkError::Format(
            "Invalid launcher component name".to_owned(),
        ));
    }

    insert_opt(
        &mut facts,
        "launchActivity".to_owned(),
        activity.map(str::to_owned),
    );
    insert_opt(
        &mut facts,
        "launchComponent".to_owned(),
        component.map(str::to_owned),
    );
    insert_opt(
        &mut facts,
        "installer".to_owned(),
        installer.map(str::to_owned),
    );
    insert_str(&mut facts, "sha256".to_owned(), report.apk_sha256.clone());
    if let Some(label) = resolved_label
        && !label.is_empty()
    {
        insert_str(&mut facts, "label".to_owned(), label);
    }
    insert_str(
        &mut facts,
        "metadataVersion".to_owned(),
        REGISTRY_METADATA_VERSION,
    );
    Ok(facts)
}

/// Host helper computing `registry_metadata` from `apk_path` (resolving path + flags + label).
#[cfg(not(target_arch = "wasm32"))]
pub fn registry_metadata_for_apk(
    apk_path: &std::path::Path,
    data_dir: &std::path::Path,
    report: &ApkReport,
    installer: Option<&str>,
) -> Result<BTreeMap<String, Option<String>>> {
    let resolved_path = std::fs::canonicalize(apk_path).unwrap_or_else(|_| apk_path.to_path_buf());
    let package = report.manifest.package.as_str();
    let first_launcher = report.manifest.launcher_activities.first();
    let activity = first_launcher
        .and_then(|l| l.target.as_deref())
        .filter(|s| !s.is_empty());
    if !is_valid_java_name(package) || activity.is_some_and(|a| !is_valid_java_name(a)) {
        return Err(ApkError::Format(
            "Invalid package or launcher class name".to_owned(),
        ));
    }

    let normalized = crate::manifest_flags::normalize_manifest_flags(apk_path, &report.manifest)?;
    let normalized_report = ApkReport {
        manifest: normalized,
        ..report.clone()
    };
    let label = crate::arsc::resolve_label(apk_path).ok();
    registry_metadata(
        &resolved_path.to_string_lossy(),
        &data_dir.to_string_lossy(),
        &normalized_report,
        installer,
        label.as_deref(),
    )
}
